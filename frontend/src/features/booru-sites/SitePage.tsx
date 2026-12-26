import { Link, useNavigate } from '@tanstack/react-router';
import { Check, Minus, RefreshCw } from 'lucide-react';
import { useEffect, useState } from 'react';

import { BooruSiteCredentialForm } from './BooruSiteCredentialForm';
import { SITE_SETTING_HELP_TEXT, SITE_SETTING_LABELS, SUGGESTION_PRESETS, type SiteSettingKey } from './BooruSitesPanelText';
import { ENGINE_LABELS, credentialFieldsForSchema, engineSupport, matchesPreset } from './shared';
import {
  ACCESS_FACETS,
  ACCESS_LABELS,
  type AccessFix,
  accessFix,
  accessText,
  allWork,
  keyPage,
  siteAccess
} from './siteAccess';
import { AccessIcon } from './SiteAccessBadges';
import { useSiteActions, useSiteFeatures, type SiteFeatures } from './useSiteActions';

import { HelpPopover } from '@/components/HelpPopover';
import { Switch } from '@/components/ui/switch';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { useBooruEngineCatalog, useBooruSites, useSiteAccessCheck } from '@/hooks/booru-sites';

const SETTINGS: SiteSettingKey[] = ['siteAutoSyncMidnight', 'siteReverseSyncEnabled', 'siteAutoFavEnabled'];

const settingAvailable = (key: SiteSettingKey, features: SiteFeatures) => {
  if (key === 'siteAutoSyncMidnight') return features.automaticFavorites;
  if (key === 'siteReverseSyncEnabled') return features.favorites;
  return features.favorites && features.autoFavorite;
};

/** Moves the focus to the first credential field, where the person types what is missing. */
const focusCredentials = () => {
  const field = document.querySelector<HTMLInputElement>('.credential-form input');
  field?.scrollIntoView({ block: 'center' });
  field?.focus();
};

/** One site: what works and the button that fixes the rest, its credentials, options and removal. */
export function SitePage({ siteId }: { siteId: string }) {
  const navigate = useNavigate();
  const sitesQuery = useBooruSites();
  const catalog = useBooruEngineCatalog().data;
  const features = useSiteFeatures();
  const actions = useSiteActions();
  const check = useSiteAccessCheck(siteId);
  const site = sitesQuery.data?.find((entry) => entry.id === siteId);
  const found = site !== undefined;
  const { refetch } = check;
  const [editing, setEditing] = useState(false);

  // Opening the page asks the site once; the list keeps the answer.
  useEffect(() => {
    if (found) void refetch();
  }, [found, siteId, refetch]);

  if (sitesQuery.isLoading) return <p className="text-muted-foreground text-sm">Loading…</p>;
  if (!site) {
    return (
      <p className="text-sm">
        This site is no longer in your accounts. <Link to="/app/settings/accounts">Back to Accounts</Link>
      </p>
    );
  }

  const engine = catalog?.engines.find((entry) => entry.type === site.engine);
  const support = engine && SUGGESTION_PRESETS.some((preset) => preset.engine === engine.type && matchesPreset(site, preset)) && engineSupport(engine);
  const schema = engine?.credentialSchema ?? 'none';
  const fields = credentialFieldsForSchema(schema);
  const signInAvailable = features.signIn && site.browserSignIn !== null;
  const hasForm = fields.username || fields.apiKey || site.engineSupportsSessionCookie;
  const access = siteAccess(site, check.data);
  const signingIn = actions.signingInId === site.id;
  const refresh = actions.refreshProgress?.siteId === site.id ? actions.refreshProgress : null;
  const working = allWork(access);
  // The credential form has no field to show where the sign-in window replaces all of them.
  const signInOnly = site.engine === 'furaffinity' && signInAvailable;
  const showForm = hasForm && !signInOnly && (editing || !working);

  const signIn = async () => {
    if (await actions.signIn(site)) await refetch();
  };
  const fixButton = (fix: AccessFix) => {
    if (fix === 'key-page') {
      return (
        <a className="btn btn-sm btn-outline-light shrink-0" href={keyPage(site.baseUrl)} target="_blank" rel="noreferrer noopener">
          Open the key page
        </a>
      );
    }
    const [label, run] =
      fix === 'sign-in'
        ? [signingIn ? 'Waiting for sign-in…' : `Sign in to ${site.browserSignIn}`, () => void signIn()]
        : fix === 'check'
          ? ['Check again', () => void refetch()]
          : [site.engine === 'furaffinity' ? 'Paste cookies' : 'Enter credentials', focusCredentials];
    return (
      <button
        type="button"
        className="btn btn-sm btn-outline-light shrink-0"
        onClick={run}
        disabled={signingIn || (fix === 'check' && check.isFetching)}
      >
        {label}
      </button>
    );
  };

  return (
    <div className="flex flex-col gap-6">
      {actions.error ? (
        <div className="alert alert-danger flex items-start gap-2" role="alert">
          <span className="flex-1">{actions.error}</span>
          <button type="button" className="btn btn-sm btn-link p-0" onClick={actions.clearError}>
            Dismiss
          </button>
        </div>
      ) : null}

      <section aria-label="What works" className="flex flex-col gap-3">
        <div className="flex items-center gap-3">
          <SiteLogo url={site.baseUrl} className="site-head-logo" />
          <span className="min-w-0 flex-1 text-muted-foreground text-sm [overflow-wrap:anywhere]">
            {new URL(site.baseUrl).host} · {ENGINE_LABELS[site.engine]}
          </span>
          <button
            type="button"
            className="btn btn-sm btn-outline-light shrink-0"
            onClick={() => void refetch()}
            disabled={check.isFetching}
            aria-label="Check again"
            title="Check again"
          >
            <RefreshCw className={check.isFetching ? 'size-4 animate-spin' : 'size-4'} aria-hidden="true" />
          </button>
        </div>
        <div className="list-group list-group-segmented" aria-busy={check.isFetching}>
          {working ? (
            <div className="list-group-item flex items-center gap-3">
              <AccessIcon state={{ state: 'ok', message: null }} />
              <span className="font-medium">{working}</span>
            </div>
          ) : (
            ACCESS_FACETS.map((facet) => {
              const state = access[facet];
              if (!state) return null;
              const fix = accessFix(facet, state, site, features.signIn);
              return (
                <div key={facet} className="list-group-item flex flex-wrap items-center gap-x-3 gap-y-2">
                  <AccessIcon state={state} />
                  <span className="min-w-0 flex-1 basis-48">
                    <span className="block font-medium">{ACCESS_LABELS[facet]}</span>
                    <span className="block text-muted-foreground text-sm [overflow-wrap:anywhere]">
                      {accessText(facet, state, site.username)}
                    </span>
                  </span>
                  {fix ? fixButton(fix) : null}
                </div>
              );
            })
          )}
        </div>
        {check.error ? (
          <p className="text-destructive text-sm m-0" role="alert">
            {(check.error as Error).message}
          </p>
        ) : null}
      </section>

      {hasForm ? (
        <section aria-labelledby="site-credentials-title">
          <h2 id="site-credentials-title" className="mb-2 text-base font-medium">
            Credentials
          </h2>
          {showForm ? (
            <BooruSiteCredentialForm
              site={site}
              schema={schema}
              loading={actions.saving}
              signInAvailable={signInAvailable}
              onSave={(payload) => actions.saveCredentials(site, payload)}
              onTest={async () => {
                await refetch();
                setEditing(false);
              }}
            />
          ) : (
            <div className="list-group list-group-segmented">
              {fields.username && site.username ? (
                <div className="list-group-item flex items-center gap-3 text-sm">
                  <span className="flex-1">{fields.usernameLabel}</span>
                  <span className="text-muted-foreground [overflow-wrap:anywhere]">{site.username}</span>
                </div>
              ) : null}
              {fields.apiKey && site.hasApiKey ? (
                <div className="list-group-item flex items-center gap-3 text-sm">
                  <span className="flex-1">{fields.apiKeyLabel}</span>
                  <span className="text-muted-foreground">saved</span>
                </div>
              ) : null}
              {site.hasSessionCookie || signInOnly ? (
                <div className="list-group-item flex items-center gap-3 text-sm">
                  <span className="flex-1">{signInAvailable ? 'Sign-in' : 'Session cookie'}</span>
                  {signInAvailable ? (
                    <button type="button" className="btn btn-sm btn-link p-0" onClick={() => void signIn()} disabled={signingIn}>
                      {signingIn ? 'Waiting for sign-in…' : site.hasSessionCookie ? 'Sign in again' : 'Sign in'}
                    </button>
                  ) : (
                    <span className="text-muted-foreground">saved</span>
                  )}
                </div>
              ) : null}
              {signInOnly ? null : (
                <div className="list-group-item">
                  <button type="button" className="btn btn-sm btn-outline-light" onClick={() => setEditing(true)}>
                    Change
                  </button>
                </div>
              )}
            </div>
          )}
        </section>
      ) : null}

      <section aria-labelledby="site-options-title">
        <h2 id="site-options-title" className="mb-2 text-base font-medium">
          Options
        </h2>
        <div className="list-group list-group-segmented">
          <SettingSwitch id={`${site.id}-enabled`} label="Show in Explore and sync" checked={site.enabled} onChange={() => void actions.toggle(site, 'enabled')} />
          {SETTINGS.map((key) => (
            <SettingSwitch
              key={key}
              id={`${site.id}-${key}`}
              label={SITE_SETTING_LABELS[key]}
              help={SITE_SETTING_HELP_TEXT[key]}
              checked={site[key]}
              disabled={!settingAvailable(key, features)}
              onChange={() => void actions.toggle(site, key)}
            />
          ))}
        </div>
        {!features.automaticFavorites ? (
          <p className="text-muted-foreground text-sm mt-2" role="status">
            Daily automatic sync is not available in this build. Use Sync favorites on Accounts to import your
            accounts now.
          </p>
        ) : null}
      </section>

      <section className="flex flex-wrap items-center gap-2" aria-label="Other actions">
        <div className="btn-help">
          <button
            type="button"
            className="btn btn-sm btn-outline-light"
            onClick={() => void actions.refreshTags(site)}
            disabled={!features.tagRefresh}
            title={features.tagRefresh ? undefined : 'Automatic tag refresh is not available in this development build.'}
          >
            Re-fetch tags
          </button>
          <HelpPopover text="Reads every post this site tagged again, one at a time, and keeps the better answer. Nothing is deleted." />
        </div>
        <button
          type="button"
          className="btn btn-sm btn-outline-danger"
          onClick={() =>
            void actions.remove(site).then((removed) => {
              if (removed) void navigate({ to: '/app/settings/accounts' });
            })
          }
        >
          Delete site
        </button>
        {/* A re-read is one paced request per post, so it runs for minutes on a real library:
            without a count the button reads as broken. */}
        {refresh ? <TagRefreshLine refresh={refresh} onStop={actions.stopRefresh} /> : null}
      </section>

      {support && (
        <section>
          <h2 id="site-support-title" className="mb-2 text-base font-medium">Supported features</h2>
          <table aria-labelledby="site-support-title" className="w-full overflow-hidden rounded-2xl bg-card text-left text-sm">
            <tbody className="divide-y-2 divide-background">
              <tr>
                <th scope="row" className="w-px p-3 align-top font-medium text-success">
                  <span className="flex items-center gap-1"><Check className="size-4" aria-hidden="true" />Supported</span>
                </th>
                <td className="p-3">{support.supported.join(' · ')}</td>
              </tr>
              <tr>
                <th scope="row" className="p-3 align-top font-medium text-muted-foreground">
                  <span className="flex items-center gap-1"><Minus className="size-4" aria-hidden="true" />Unavailable</span>
                </th>
                <td className="p-3">{support.unavailable.join(' · ') || 'None'}</td>
              </tr>
            </tbody>
          </table>
        </section>
      )}
    </div>
  );
}

function SettingSwitch({
  id,
  label,
  help,
  checked,
  disabled,
  onChange
}: {
  id: string;
  label: string;
  help?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: () => void;
}) {
  return (
    <div className="list-group-item form-check form-switch favorites-site-switch m-0">
      <Switch id={id} checked={checked} disabled={disabled} onChange={onChange} />
      <span className="favorites-switch-label-wrap">
        <label className="form-check-label text-sm" htmlFor={id}>
          {label}
        </label>
        {help ? <HelpPopover text={help} /> : null}
      </span>
    </div>
  );
}

function TagRefreshLine({
  refresh,
  onStop
}: {
  refresh: NonNullable<ReturnType<typeof useSiteActions>['refreshProgress']>;
  onStop: () => void;
}) {
  const running = refresh.status === 'running';
  return (
    <span className="flex basis-full flex-wrap items-center gap-3 text-muted-foreground text-sm">
      <span>
        {running ? 'Re-reading tags' : 'Re-read'} {refresh.processed}/{refresh.total} · {refresh.updated} updated
        {refresh.failed > 0 ? ` · ${refresh.failed} failed` : ''}
      </span>
      {running ? (
        <button type="button" className="btn btn-sm btn-outline-light" onClick={onStop}>
          Stop
        </button>
      ) : null}
    </span>
  );
}

