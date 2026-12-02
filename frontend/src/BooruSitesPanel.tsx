import { useCallback, useState } from 'react';
import { toast } from 'sonner';

import {
  api,
  type BooruCredentialSchema,
  type BooruEngineType,
  type BooruSite
} from './api';

import { useChoose, useConfirm } from '@/components/confirm-dialog';
import { AddBooruSiteForm } from '@/features/booru-sites/BooruSiteForms';
import {
  SUGGESTION_PRESETS,
  type SiteSettingKey
} from '@/features/booru-sites/BooruSitesPanelText';
import {
  ConfiguredSiteCard,
  type SiteFeatures,
  type SiteTestLine
} from '@/features/booru-sites/ConfiguredSiteCard';
import type { BooruCredentialUpdatePayload } from '@/features/booru-sites/formSchemas';
import { askSiteRemoval } from '@/features/booru-sites/siteRemoval';
import { SiteSuggestions, type SuggestionPreset } from '@/features/booru-sites/SiteSuggestions';
import { moved, siteTestLines } from '@/features/booru-sites/siteTest';
import {
  useBooruEngineCatalog,
  useBooruSites,
  useCreateBooruSite,
  useBooruTagRefresh,
  useCancelBooruTagRefresh,
  useStartBooruTagRefresh,
  useDeleteBooruSite,
  useDetectBooruEngine,
  useReorderBooruSites,
  useTestBooruSite,
  useUpdateBooruSite
} from '@/hooks/booru-sites';
import { useDeviceProfile } from '@/hooks/device';

type Props = {
  className?: string;
  showSuggestions?: boolean;
};

export const BooruSitesPanel = ({
  className,
  showSuggestions = false
}: Props) => {
  const capabilities = useDeviceProfile().data?.capabilities;
  const favoritesAvailable = capabilities?.favorites !== false;
  const automaticFavoritesAvailable = favoritesAvailable && capabilities?.favoritesAutoSync !== false;
  const autoFavoriteAvailable = capabilities?.autoFavorite !== false;
  const tagRefreshAvailable = capabilities?.tagRefresh !== false;
  const signInAvailable = capabilities?.browserSignIn === true;
  const features: SiteFeatures = {
    favorites: favoritesAvailable,
    automaticFavorites: automaticFavoritesAvailable,
    autoFavorite: autoFavoriteAvailable,
    tagRefresh: tagRefreshAvailable,
    signIn: signInAvailable
  };
  const [signingInId, setSigningInId] = useState<string | null>(null);
  const sitesQuery = useBooruSites();
  const catalogQuery = useBooruEngineCatalog();
  const sites = sitesQuery.data ?? [];
  const catalog = catalogQuery.data ?? null;
  const loading = sitesQuery.isLoading || catalogQuery.isLoading;
  const createSiteMutation = useCreateBooruSite();
  const updateSiteMutation = useUpdateBooruSite();
  const deleteSiteMutation = useDeleteBooruSite();
  const startTagRefreshMutation = useStartBooruTagRefresh();
  const cancelTagRefreshMutation = useCancelBooruTagRefresh();
  const [tagRefreshWatched, setTagRefreshWatched] = useState(false);
  const tagRefresh = useBooruTagRefresh(tagRefreshWatched);
  const refreshProgress = tagRefresh.data ?? null;
  const testSiteMutation = useTestBooruSite();
  const reorderSitesMutation = useReorderBooruSites();
  const detectEngineMutation = useDetectBooruEngine();
  const confirm = useConfirm();
  const choose = useChoose();
  const [localError, setLocalError] = useState<string | null>(null);
  const error =
    localError ??
    (sitesQuery.error as Error | null)?.message ??
    (catalogQuery.error as Error | null)?.message ??
    null;
  const [testingId, setTestingId] = useState<string | null>(null);
  const [testResults, setTestResults] = useState<Record<string, SiteTestLine[]>>({});
  const [formPrefill, setFormPrefill] = useState<{
    name: string;
    baseUrl: string;
    engine: BooruEngineType;
    credentialSchema: BooruCredentialSchema;
    supportsSessionCookie: boolean;
  } | null>(null);
  const [showAddSiteForm, setShowAddSiteForm] = useState(!showSuggestions);
  const [addFormInstance, setAddFormInstance] = useState(0);

  const reload = async () => {
    setLocalError(null);
    await Promise.all([sitesQuery.refetch(), catalogQuery.refetch()]);
  };

  const toggleEnabled = async (site: BooruSite) => {
    try {
      await updateSiteMutation.mutateAsync({
        id: site.id,
        payload: { enabled: !site.enabled }
      });
    } catch (err) {
      setLocalError((err as Error).message);
    }
  };

  const toggleSiteSetting = async (site: BooruSite, key: SiteSettingKey) => {
    try {
      await updateSiteMutation.mutateAsync({
        id: site.id,
        payload: { [key]: !site[key] }
      });
    } catch (err) {
      setLocalError((err as Error).message);
    }
  };

  const saveCredentials = async (
    site: BooruSite,
    payload: BooruCredentialUpdatePayload
  ) => {
    try {
      return await updateSiteMutation.mutateAsync({ id: site.id, payload });
    } catch (err) {
      setLocalError((err as Error).message);
      throw err;
    }
  };

  const signIn = async (site: BooruSite) => {
    setSigningInId(site.id);
    try {
      const session = await api.signInBooruSite(site.id);
      if (!session.sessionCookie) return;
      await saveCredentials(site, {
        sessionCookie: session.sessionCookie,
        ...(session.username ? { username: session.username } : {})
      });
      await testSite(site);
    } catch (err) {
      setLocalError((err as Error).message);
    } finally {
      setSigningInId(null);
    }
  };

  // In the desktop app FurAffinity needs no form: add it, then open its sign-in window.
  const addFurAffinity = async (preset: SuggestionPreset) => {
    try {
      const site =
        sites.find((existing) => existing.engine === 'furaffinity') ??
        (await createSiteMutation.mutateAsync({
          name: preset.name,
          engine: preset.engine,
          baseUrl: preset.baseUrl,
          enabled: true
        }));
      setShowAddSiteForm(false);
      await signIn(site);
    } catch (err) {
      setLocalError((err as Error).message);
    }
  };

  // Covers the site being added too, so a second click cannot add FurAffinity twice.
  const furAffinityBusy = signingInId !== null || createSiteMutation.isPending;

  const deleteSite = async (site: BooruSite) => {
    try {
      const counts = await api.getBooruSiteRemoval(site.id);
      const downloaded = await askSiteRemoval(choose, site.name, counts);
      if (!downloaded) return;
      await deleteSiteMutation.mutateAsync({ id: site.id, downloaded });
    } catch (err) {
      setLocalError((err as Error).message);
    }
  };

  /**
   * Reads this site's posts again, in place. Nothing is removed first, and a
   * post that answers without categories leaves what is stored alone — so a
   * site that has started challenging its callers costs a run, not the tags.
   */
  const refreshSiteTags = async (site: BooruSite) => {
    const confirmed = await confirm(
      `Reads every post ${site.name} tagged again, one at a time, and keeps the better answer. Nothing is deleted, so a run that the site refuses changes nothing.`,
      { title: `Re-read tags from ${site.name}`, confirmLabel: 'Start' }
    );
    if (!confirmed) return;
    setTagRefreshWatched(true);
    try {
      const { status, progress } =
        await startTagRefreshMutation.mutateAsync(site.id);
      if (status === 'busy') {
        toast.info('A tag re-read is already running.');
        return;
      }
      if (progress.total === 0) {
        toast.success(`Nothing to re-read for ${site.name}`, {
          description: 'Every post from this site already has its categories.'
        });
      }
    } catch (err) {
      setLocalError((err as Error).message);
    }
  };

  const testSite = async (site: BooruSite) => {
    setTestingId(site.id);
    try {
      const lines = siteTestLines(await testSiteMutation.mutateAsync(site.id));
      setTestResults((prev) => ({ ...prev, [site.id]: lines }));
    } catch (err) {
      setTestResults((prev) => ({
        ...prev,
        [site.id]: [{ ok: false, label: (err as Error).message }]
      }));
    } finally {
      setTestingId(null);
    }
  };

  const moveSite = async (site: BooruSite, direction: -1 | 1) => {
    const order = moved(sites, site.id, direction);
    if (!order) return;
    try {
      await reorderSitesMutation.mutateAsync(order);
    } catch (err) {
      setLocalError((err as Error).message);
    }
  };

  const credentialSchemaFor = (site: BooruSite) =>
    catalog?.engines.find((entry) => entry.type === site.engine)
      ?.credentialSchema ?? 'none';
  const detectBooru = useCallback(
    (baseUrl: string) => detectEngineMutation.mutateAsync(baseUrl),
    [detectEngineMutation]
  );
  if (loading) return <div className={className}>Loading booru sites…</div>;

  const pickSuggestion = (preset: SuggestionPreset) => {
    if (preset.engine === 'furaffinity' && signInAvailable) {
      void addFurAffinity(preset);
      return;
    }
    const engine = catalog?.engines.find((entry) => entry.type === preset.engine);
    setFormPrefill({
      name: preset.name,
      baseUrl: preset.baseUrl,
      engine: preset.engine,
      credentialSchema: engine?.credentialSchema ?? 'none',
      supportsSessionCookie: engine?.supportsSessionCookie ?? false
    });
    setShowAddSiteForm(true);
  };

  const suggestionCards = SUGGESTION_PRESETS.filter((preset) =>
    catalog?.presets.some((existingPreset) => existingPreset.key === preset.key)
  );

  return (
    <div className={className}>
      {error ? (
        <div className="alert alert-danger" role="alert">
          {error}
          <button
            type="button"
            className="btn btn-sm btn-link"
            onClick={() => setLocalError(null)}
          >
            dismiss
          </button>
        </div>
      ) : null}

      {showSuggestions ? (
        <div className="mb-0">
          <hr className="favorites-configured-divider" />
          <h5 className="text-foreground mb-1">Supported sites</h5>
          <p className="text-muted-foreground text-sm mb-3">
            Unsupported sites may behave unexpectedly.
          </p>
          <SiteSuggestions
            presets={suggestionCards}
            busyEngine={furAffinityBusy ? 'furaffinity' : null}
            onPick={pickSuggestion}
            onCustom={() => {
              setFormPrefill(null);
              setShowAddSiteForm(true);
              setAddFormInstance((current) => current + 1);
            }}
          />
          {showAddSiteForm ? (
            <div className="mt-4">
              <h5 className="text-foreground">Add custom booru site</h5>
              <AddBooruSiteForm
                key={`add-site-form-${addFormInstance}`}
                signInAvailable={signInAvailable}
                prefill={formPrefill}
                onDetect={detectBooru}
                onCreate={async (payload) => {
                  await createSiteMutation.mutateAsync(payload);
                  setFormPrefill(null);
                  setAddFormInstance((current) => current + 1);
                  setShowAddSiteForm(false);
                  await reload();
                }}
              />
            </div>
          ) : null}
        </div>
      ) : null}

      <div className={showSuggestions ? 'mt-6' : undefined}>
        <h5 className="text-foreground m-0">Configured sites</h5>
        {sites.length === 0 ? (
          <p className="text-muted-foreground text-sm">
            No sites configured. Choose a suggested site or add a custom address to browse Explore.
          </p>
        ) : (
          <div className="mt-3 mb-6 flex flex-col gap-3">
            {[...sites]
              .sort((a, b) => a.sortOrder - b.sortOrder)
              .map((site) => (
                <ConfiguredSiteCard
                  key={site.id}
                  site={site}
                  schema={credentialSchemaFor(site)}
                  features={features}
                  test={testResults[site.id]}
                  testing={testingId === site.id}
                  saving={updateSiteMutation.isPending}
                  signingIn={signingInId === site.id}
                  refresh={refreshProgress?.siteId === site.id ? refreshProgress : null}
                  onMove={(direction) => void moveSite(site, direction)}
                  onToggleEnabled={() => void toggleEnabled(site)}
                  onToggleSetting={(key) => void toggleSiteSetting(site, key)}
                  onSignIn={() => signIn(site)}
                  onSave={(payload) => saveCredentials(site, payload)}
                  onTest={() => testSite(site)}
                  onRefreshTags={() => void refreshSiteTags(site)}
                  onStopRefresh={() => void cancelTagRefreshMutation.mutateAsync()}
                  onDelete={() => void deleteSite(site)}
                />
              ))}
          </div>
        )}
      </div>

      {!showSuggestions ? (
        <>
          <h5 className="mt-6 text-foreground">Add custom booru site</h5>
          <AddBooruSiteForm
            signInAvailable={signInAvailable}
            prefill={formPrefill}
            onDetect={detectBooru}
            onCreate={async (payload) => {
              await createSiteMutation.mutateAsync(payload);
              setFormPrefill(null);
              await reload();
            }}
          />
        </>
      ) : null}
    </div>
  );
};
