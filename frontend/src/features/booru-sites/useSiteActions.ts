import { useState } from 'react';
import { toast } from 'sonner';

import type { SiteSettingKey } from './BooruSitesPanelText';
import type { BooruCredentialUpdatePayload } from './formSchemas';
import { askSiteRemoval } from './siteRemoval';

import { api, type BooruSite } from '@/api';
import { useChoose, useConfirm } from '@/components/confirm-dialog';
import {
  useBooruTagRefresh,
  useCancelBooruTagRefresh,
  useDeleteBooruSite,
  useStartBooruTagRefresh,
  useUpdateBooruSite
} from '@/hooks/booru-sites';
import { useDeviceProfile } from '@/hooks/device';

/** What this build lets a site do; a switch whose feature is missing stays visible but disabled. */
export type SiteFeatures = {
  favorites: boolean;
  automaticFavorites: boolean;
  autoFavorite: boolean;
  tagRefresh: boolean;
  signIn: boolean;
};

export function useSiteFeatures(): SiteFeatures {
  const capabilities = useDeviceProfile().data?.capabilities;
  const favorites = capabilities?.favorites !== false;
  return {
    favorites,
    automaticFavorites: favorites && capabilities?.favoritesAutoSync !== false,
    autoFavorite: capabilities?.autoFavorite !== false,
    tagRefresh: capabilities?.tagRefresh !== false,
    signIn: capabilities?.browserSignIn === true
  };
}

/** The changes a person makes to one site; each failure lands in `error`. */
export function useSiteActions() {
  const updateSite = useUpdateBooruSite();
  const deleteSiteMutation = useDeleteBooruSite();
  const startTagRefresh = useStartBooruTagRefresh();
  const cancelTagRefresh = useCancelBooruTagRefresh();
  const [tagRefreshWatched, setTagRefreshWatched] = useState(false);
  const tagRefresh = useBooruTagRefresh(tagRefreshWatched);
  const confirm = useConfirm();
  const choose = useChoose();
  const [error, setError] = useState<string | null>(null);
  const [signingInId, setSigningInId] = useState<string | null>(null);

  const failed = (err: unknown) => setError((err as Error).message);

  const update = async (site: BooruSite, payload: BooruCredentialUpdatePayload | Partial<BooruSite>) => {
    try {
      return await updateSite.mutateAsync({ id: site.id, payload });
    } catch (err) {
      failed(err);
      throw err;
    }
  };

  /** Opens the app's sign-in window and saves the session it ends with; false when closed. */
  const signIn = async (site: BooruSite) => {
    setSigningInId(site.id);
    try {
      const session = await api.signInBooruSite(site.id);
      if (!session.sessionCookie) return false;
      await update(site, {
        sessionCookie: session.sessionCookie,
        ...(session.username ? { username: session.username } : {})
      });
      return true;
    } catch (err) {
      failed(err);
      return false;
    } finally {
      setSigningInId(null);
    }
  };

  /** True once the site is gone. */
  const remove = async (site: BooruSite) => {
    try {
      const counts = await api.getBooruSiteRemoval(site.id);
      const downloaded = await askSiteRemoval(choose, site.name, counts);
      if (!downloaded) return false;
      await deleteSiteMutation.mutateAsync({ id: site.id, downloaded });
      return true;
    } catch (err) {
      failed(err);
      return false;
    }
  };

  /**
   * Reads this site's posts again, in place. Nothing is removed first, and a
   * post that answers without categories leaves what is stored alone — so a
   * site that has started challenging its callers costs a run, not the tags.
   */
  const refreshTags = async (site: BooruSite) => {
    const confirmed = await confirm(
      `Reads every post ${site.name} tagged again, one at a time, and keeps the better answer. Nothing is deleted, so a run that the site refuses changes nothing.`,
      { title: `Re-read tags from ${site.name}`, confirmLabel: 'Start' }
    );
    if (!confirmed) return;
    setTagRefreshWatched(true);
    try {
      const { status, progress } = await startTagRefresh.mutateAsync(site.id);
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
      failed(err);
    }
  };

  return {
    error,
    clearError: () => setError(null),
    saving: updateSite.isPending,
    signingInId,
    refreshProgress: tagRefresh.data ?? null,
    toggle: (site: BooruSite, key: SiteSettingKey | 'enabled') =>
      update(site, { [key]: !site[key] }).catch(() => undefined),
    saveCredentials: (site: BooruSite, payload: BooruCredentialUpdatePayload) => update(site, payload),
    signIn,
    remove,
    refreshTags,
    stopRefresh: () => cancelTagRefresh.mutateAsync().catch(failed)
  };
}
