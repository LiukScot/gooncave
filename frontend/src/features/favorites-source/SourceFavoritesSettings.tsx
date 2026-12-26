import { Link } from '@tanstack/react-router';
import { ChevronDown, ChevronRight, Globe, ScanSearch, type LucideIcon } from 'lucide-react';
import { useState, type ReactNode } from 'react';

import { canonicalizeSourceKey, type FetchState, type progressSegments } from './sourceFavorites';
import { canTargetSource } from './sourceLabels';

import type { CredentialProvider, SourceProgress, SourceEntry } from '@/api';
import { Switch } from '@/components/ui/switch';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { PanelMultiChoice } from '@/features/shell/SearchPanel';

const count = (value: number) => new Intl.NumberFormat().format(value);

export interface SourceFavoritesSettingsProps {
  sources: (SourceEntry & { url?: string })[];
  sourceProgress: SourceProgress;
  sourceState: FetchState;
  initialized: boolean;
  sourceProgressSegments: ReturnType<typeof progressSegments>;
  targetSet: Set<string>;

  saucenaoReady: boolean;
  credentialsState: FetchState;
  credentialLastProvider: CredentialProvider | null;
  credentialInputs: Record<
    CredentialProvider,
    { username: string; apiKey: string }
  >;
  credentialExpanded: Record<CredentialProvider, boolean>;

  toggleTargetSource: (key: string) => void;
  automatic: boolean;
  setAutomatic: (value: boolean) => void;
  chooseAnySite: () => void;
  searchAgain: () => Promise<void>;

  logoutCredential: (provider: CredentialProvider) => Promise<void>;
  saveCredential: (provider: CredentialProvider) => Promise<void>;
  updateCredentialInput: (
    provider: CredentialProvider,
    field: 'username' | 'apiKey',
    value: string
  ) => void;
  setCredentialExpanded: (
    updater: (
      prev: Record<CredentialProvider, boolean>
    ) => Record<CredentialProvider, boolean>
  ) => void;
}

function SourceOption({ icon: Icon, title, description, children }: {
  icon: LucideIcon;
  title: string;
  description: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const Arrow = open ? ChevronDown : ChevronRight;
  return <>
    <button type="button" className="list-group-item flex w-full items-center gap-3 text-left text-foreground"
      aria-expanded={open} onClick={() => setOpen(!open)}>
      <Icon className="size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <span className="flex-1 min-w-0">
        <span className="block font-medium">{title}</span>
        <span className="block text-muted-foreground text-xs wrap-anywhere">{description}</span>
      </span>
      <Arrow className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
    </button>
    {open && <div className="list-group-item flex flex-col gap-3">{children}</div>}
  </>;
}

export function SourceFavoritesSettings({
  sources,
  sourceProgress,
  sourceState,
  initialized,
  sourceProgressSegments,
  targetSet,
  saucenaoReady,
  credentialsState,
  credentialLastProvider,
  credentialInputs,
  credentialExpanded,
  toggleTargetSource,
  automatic,
  setAutomatic,
  chooseAnySite,
  searchAgain,
  logoutCredential,
  saveCredential,
  updateCredentialInput,
  setCredentialExpanded
}: SourceFavoritesSettingsProps) {
  const sites = sources.filter(({ key }) => canTargetSource(key));
  const preferred = sites.filter(({ key }) => targetSet.has(canonicalizeSourceKey(key)));
  const unavailable = targetSet.size > 0 && !preferred.length;
  const disabled = sourceState.loading || !sites.length;
  const series = [
    ['matched', 'found', 'bg-success'],
    ['pending', 'pending', 'bg-blue-600 dark:bg-blue-300'],
    ['failed', 'stopped', 'source-progress-stopped']
  ] as const;
  return (
    <div className="col-12">
      {!initialized ? (
        sourceState.error
          ? <p role="alert">Could not load File sources. {sourceState.error} Reopen this page to try again.</p>
          : <p role="status">Loading File sources…</p>
      ) : (<>
        {sourceState.error && <p role="alert" className="text-destructive mb-2">{sourceState.error}</p>}
        {(!sites.length || unavailable) && (
          <p className="text-muted-foreground mb-3">
            {unavailable ? 'No preferred site is enabled. Choose Any site or ' : 'Enable a site to find sources. '}
            <Link to="/app/settings/accounts" className="underline">Configure accounts</Link>
          </p>
        )}
        <section className="settings-section">
          <h2 className="h5 mb-1">Automatic search</h2>
          <p className="text-sm text-muted-foreground mb-3">
            Search daily for a week, then wait 7, 14, 28 and 90 days between attempts. After that, use Search again to retry manually.
          </p>
          <div className="list-group list-group-segmented">
            <div className="list-group-item flex items-center gap-3">
              <ScanSearch className="size-5 text-muted-foreground shrink-0" aria-hidden="true" />
              <span className="flex-1 min-w-0">
                <label className="block font-medium" htmlFor="automatic-sources">Find sources automatically</label>
                <span className="block text-muted-foreground text-xs">
                  Send a small preview to Fluffle and, if connected, SauceNAO to find the original post and copy its tags.
                </span>
              </span>
              <Switch id="automatic-sources" className="shrink-0" checked={automatic}
                disabled={sourceState.loading || (!automatic && (!sites.length || unavailable))}
                onChange={() => setAutomatic(!automatic)} />
            </div>
            <SourceOption icon={Globe} title="Preferred sites" description={unavailable
              ? 'Your preferred sites are unavailable.'
              : preferred.length
                ? `Keep other tags. Stop at the retry limit or when a match has tags from ${new Intl.ListFormat('en', { type: 'disjunction' }).format(preferred.map(site => site.label))}.`
                : 'Any site. Stop at the first matching post with tags from an enabled site.'}>
              <div className="preferred-sites">
                <PanelMultiChoice label="Preferred sites" options={[
                  {
                    label: 'Any site', icon: <Globe className="size-4 shrink-0" aria-hidden="true" />,
                    pressed: !targetSet.size, disabled: sourceState.loading, onToggle: chooseAnySite
                  },
                  ...sites.map(({ key, label, url }) => ({
                    key, label, icon: <SiteLogo url={url ?? ''} className="panel-pill-logo" />,
                    pressed: targetSet.has(canonicalizeSourceKey(key)),
                    disabled: sourceState.loading, onToggle: () => toggleTargetSource(key)
                  }))
                ]} />
              </div>
            </SourceOption>
          </div>
        </section>
        <section className="settings-section">
          <h2 className="h5 mb-3">Search activity</h2>
          <div className="source-progress-bar" aria-hidden="true">
            {series.map(([key, , color]) => sourceProgressSegments[key] > 0 && (
              <div key={key} className={`source-progress-segment ${color}`} style={{ width: `${sourceProgressSegments[key]}%` }} />
            ))}
          </div>
          <div className="source-progress-legend text-muted-foreground text-sm mt-2">
            {series.map(([key, label, color]) => (
              <span key={key} className="source-progress-legend-item">
                <span className={`source-progress-dot ${color}`} />
                {count(sourceProgress[key])} {label}
              </span>
            ))}
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 mt-2">
            <p className="text-sm" role="status">
              {sourceProgress.queued > 0
                ? `${count(sourceProgress.queued)} ${sourceProgress.queued === 1 ? 'file' : 'files'} left to search now`
                : !automatic || unavailable || !sites.length ? 'Automatic searches paused' : 'Nothing left to search now'}
            </p>
            <button type="button" className="btn btn-outline-light btn-sm" disabled={disabled || unavailable || !sourceProgress.failed}
              onClick={() => void searchAgain()}>Search again ({count(sourceProgress.failed)})</button>
          </div>
        </section>
      </>)}
      <section className="settings-section">
        <h2 className="h5 mb-3">Search services</h2>
        <div className="credential-grid">
          <div className="credential-col">
            <div className="border border-secondary rounded p-2 credential-card">
              <div className="flex flex-wrap justify-between items-center gap-2">
                <div className="font-semibold">SauceNAO</div>
                <div className="flex items-center gap-2">
                  {saucenaoReady ? (
                    <>
                      <button
                        type="button"
                        className="btn btn-outline-light btn-sm"
                        onClick={() => void logoutCredential('SAUCENAO')}
                        disabled={credentialsState.loading}
                      >
                        Remove key
                      </button>
                      <span className="btn btn-success btn-sm credential-status">
                        Key saved
                      </span>
                    </>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="btn btn-outline-light btn-sm"
                        onClick={() =>
                          setCredentialExpanded((prev) => ({
                            ...prev,
                            SAUCENAO: true
                          }))
                        }
                        disabled={credentialsState.loading}
                      >
                        Add key
                      </button>
                      <span className="btn btn-danger btn-sm credential-status">
                        No key
                      </span>
                    </>
                  )}
                </div>
              </div>
              {!saucenaoReady && credentialExpanded.SAUCENAO ? (
                <div
                  className="mt-2 credential-fields"
                  id="credential-saucenao"
                >
                  <label
                    className="form-label text-sm text-muted-foreground"
                    htmlFor="cred-saucenao-apikey"
                  >
                    API key
                  </label>
                  <input
                    id="cred-saucenao-apikey"
                    name="saucenao-api-key"
                    type="password"
                    className="form-control form-control-sm"
                    value={credentialInputs.SAUCENAO.apiKey}
                    onChange={(event) =>
                      updateCredentialInput(
                        'SAUCENAO',
                        'apiKey',
                        event.target.value
                      )
                    }
                    placeholder="Enter API key"
                    disabled={credentialsState.loading}
                  />
                  <div className="flex items-center gap-2 mt-2">
                    <button
                      className="btn btn-outline-light btn-sm"
                      onClick={() => void saveCredential('SAUCENAO')}
                      disabled={credentialsState.loading}
                    >
                      Save
                    </button>
                  </div>
                </div>
              ) : null}
            </div>
          </div>
          <div className="credential-col">
            <div className="border border-secondary rounded p-2 credential-card">
              <div className="flex flex-wrap justify-between items-center gap-2">
                <div className="flex items-center gap-2 flex-wrap">
                  <div className="font-semibold">Fluffle</div>
                  <div className="text-muted-foreground text-sm">
                    No login required.
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <span className="btn btn-success btn-sm credential-status">
                    Ready
                  </span>
                </div>
              </div>
            </div>
          </div>
        </div>
        {credentialsState.error && credentialLastProvider === 'SAUCENAO' ? (
          <div className="text-destructive text-sm mb-2">
            Credentials error: {credentialsState.error}
          </div>
        ) : null}
      </section>
    </div>
  );
}
