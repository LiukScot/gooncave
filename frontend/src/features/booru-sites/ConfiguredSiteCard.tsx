import type { BooruCredentialSchema, BooruSite, TagRefreshProgress } from '@/api';
import { HelpPopover } from '@/components/HelpPopover';
import { BooruSiteCredentialForm } from '@/features/booru-sites/BooruSiteCredentialForm';
import {
  SITE_SETTING_HELP_TEXT,
  SITE_SETTING_LABELS,
  type SiteSettingKey
} from '@/features/booru-sites/BooruSitesPanelText';
import type { BooruCredentialUpdatePayload } from '@/features/booru-sites/formSchemas';
import { ENGINE_LABELS, credentialFieldsForSchema } from '@/features/booru-sites/shared';

export type SiteTestLine = { ok: boolean; label: string };

/** What this build lets a site do; a switch whose feature is missing stays visible but disabled. */
export type SiteFeatures = {
  favorites: boolean;
  automaticFavorites: boolean;
  autoFavorite: boolean;
  tagRefresh: boolean;
  signIn: boolean;
};

export type ConfiguredSiteCardProps = {
  site: BooruSite;
  schema: BooruCredentialSchema;
  features: SiteFeatures;
  test: SiteTestLine[] | undefined;
  testing: boolean;
  saving: boolean;
  signingIn: boolean;
  /** The running or last tag re-read, when it is this site's. */
  refresh: TagRefreshProgress | null;
  onMove: (direction: -1 | 1) => void;
  onToggleEnabled: () => void;
  onToggleSetting: (key: SiteSettingKey) => void;
  onSignIn: () => Promise<void>;
  onSave: (payload: BooruCredentialUpdatePayload) => Promise<BooruSite>;
  onTest: () => Promise<void>;
  onRefreshTags: () => void;
  onStopRefresh: () => void;
  onDelete: () => void;
};

const SWITCH_IDS: Record<SiteSettingKey, string> = {
  siteAutoSyncMidnight: 'site-auto-sync-midnight',
  siteReverseSyncEnabled: 'site-reverse-sync-enabled',
  siteAutoFavEnabled: 'site-auto-fav-enabled'
};

const settingAvailable = (key: SiteSettingKey, features: SiteFeatures) => {
  if (key === 'siteAutoSyncMidnight') return features.automaticFavorites;
  if (key === 'siteReverseSyncEnabled') return features.favorites;
  return features.favorites && features.autoFavorite;
};

/** One configured booru site: order, switches, credentials, tag re-read progress and test result. */
export function ConfiguredSiteCard({
  site,
  schema,
  features,
  test,
  testing,
  saving,
  signingIn,
  refresh,
  onMove,
  onToggleEnabled,
  onToggleSetting,
  onSignIn,
  onSave,
  onTest,
  onRefreshTags,
  onStopRefresh,
  onDelete
}: ConfiguredSiteCardProps) {
  const fields = credentialFieldsForSchema(schema);
  const hasCredentials = fields.username || fields.apiKey;
  const refreshRunning = refresh?.status === 'running';
  return (
    <div className="border border-secondary rounded p-4 text-foreground">
      <div className="flex flex-wrap items-center gap-2">
        <div className="min-w-0 grow basis-full sm:basis-0">
          <strong>{site.name}</strong>{' '}
          <span className="text-muted-foreground text-sm [overflow-wrap:anywhere]">
            {ENGINE_LABELS[site.engine]} · {site.baseUrl}
            {site.isPreset ? ' · preset' : ''}
          </span>
        </div>
        <div className="ms-auto flex shrink-0 items-center gap-2">
          <button type="button" className="btn btn-sm btn-outline-light" onClick={() => onMove(-1)} title="Move up">
            ↑
          </button>
          <button type="button" className="btn btn-sm btn-outline-light" onClick={() => onMove(1)} title="Move down">
            ↓
          </button>
          <div className="form-check form-switch favorites-site-switch favorites-site-switch--tight m-0">
            <input
              className="form-check-input"
              type="checkbox"
              id={`enabled-${site.id}`}
              checked={site.enabled}
              onChange={onToggleEnabled}
            />
            <label className="form-check-label text-muted-foreground text-sm" htmlFor={`enabled-${site.id}`}>
              enabled
            </label>
          </div>
        </div>
      </div>

      <div className="favorites-site-toggle-grid mt-2">
        {(Object.keys(SWITCH_IDS) as SiteSettingKey[]).map((key) => {
          const id = `${site.id}-${SWITCH_IDS[key]}`;
          return (
            <div key={key} className="favorites-site-toggle-col">
              <div className="form-check form-switch favorites-site-switch">
                <input
                  className="form-check-input"
                  type="checkbox"
                  id={id}
                  checked={site[key]}
                  disabled={!settingAvailable(key, features)}
                  onChange={() => onToggleSetting(key)}
                />
                <span className="favorites-switch-label-wrap">
                  <label className="form-check-label text-muted-foreground text-sm" htmlFor={id}>
                    {SITE_SETTING_LABELS[key]}
                  </label>
                  <HelpPopover text={SITE_SETTING_HELP_TEXT[key]} />
                </span>
              </div>
            </div>
          );
        })}
      </div>

      {!features.automaticFavorites ? (
        <p className="text-muted-foreground text-sm mt-2" role="status">
          Daily automatic sync is not available in this build. Use Sync favorites above to import your accounts now.
        </p>
      ) : null}
      {hasCredentials ? (
        <BooruSiteCredentialForm
          site={site}
          schema={schema}
          loading={saving}
          testing={testing}
          tagRefreshAvailable={features.tagRefresh}
          onSignIn={features.signIn && site.browserSignIn ? onSignIn : undefined}
          signingIn={signingIn}
          onSave={onSave}
          onTest={onTest}
          onClearTags={onRefreshTags}
          onDelete={onDelete}
        />
      ) : null}

      {/* A re-read is one paced request per post, so it runs for minutes on a real library:
          without a count the button reads as broken. */}
      {refresh ? (
        <div className="mt-2 flex flex-wrap items-center gap-3 text-muted-foreground text-sm">
          <span>
            {refreshRunning ? 'Re-reading tags' : 'Re-read'} {refresh.processed}/{refresh.total} ·{' '}
            {refresh.updated} updated
            {refresh.failed > 0 ? ` · ${refresh.failed} failed` : ''}
          </span>
          {refreshRunning ? (
            <button type="button" className="btn btn-sm btn-outline-light shrink-0" onClick={onStopRefresh}>
              Stop
            </button>
          ) : null}
        </div>
      ) : null}

      {!hasCredentials ? (
        <div className="mt-2 flex flex-wrap gap-2">
          <button
            type="button"
            className="btn btn-sm btn-outline-light shrink-0 whitespace-nowrap"
            onClick={() => void onTest()}
            disabled={testing}
          >
            {testing ? 'Testing…' : 'Test connection'}
          </button>
          <button
            type="button"
            className="btn btn-sm btn-outline-danger shrink-0 whitespace-nowrap"
            onClick={onDelete}
          >
            Delete site
          </button>
        </div>
      ) : null}

      {test ? (
        <div className="text-sm mt-2">
          {test.map((line) => (
            <div key={line.label} className={line.ok ? 'text-success' : 'text-destructive'}>
              {line.ok ? '✓ ' : '✗ '} {line.label}
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
