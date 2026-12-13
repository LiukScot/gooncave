import { Link } from '@tanstack/react-router';

import type { FetchState, progressSegments } from './sourceFavorites';
import { canTargetSource } from './sourceLabels';

import type { CredentialProvider, SourceProgress, SourceEntry } from '@/api';
import { HelpPopover } from '@/components/HelpPopover';
import { Switch } from '@/components/ui/switch';

const SHOW_HELP = "Lists this site's matches in a file's Sources.";
const TARGET_HELP = 'Searches each file until it has tags from this site, daily for a week, then after 1, 2 and 4 weeks and every 3 months.';
const HITS_HELP = 'Files with tags from this site.';
const count = (value: number) => new Intl.NumberFormat().format(value);

export interface SourceFavoritesSettingsProps {
  sources: SourceEntry[];
  sourceProgress: SourceProgress;
  sourceState: FetchState;
  sourceProgressSegments: ReturnType<typeof progressSegments>;
  displaySet: Set<string>;
  targetSet: Set<string>;

  saucenaoReady: boolean;
  credentialsState: FetchState;
  credentialLastProvider: CredentialProvider | null;
  credentialInputs: Record<
    CredentialProvider,
    { username: string; apiKey: string }
  >;
  credentialExpanded: Record<CredentialProvider, boolean>;

  toggleDisplaySource: (key: string) => void;
  toggleTargetSource: (key: string) => void;
  setAllDisplay: (value: boolean) => void;
  setAllTargets: (value: boolean) => void;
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

export function SourceFavoritesSettings({
  sources,
  sourceProgress,
  sourceState,
  sourceProgressSegments,
  displaySet,
  targetSet,
  saucenaoReady,
  credentialsState,
  credentialLastProvider,
  credentialInputs,
  credentialExpanded,
  toggleDisplaySource,
  toggleTargetSource,
  setAllDisplay,
  setAllTargets,
  searchAgain,
  logoutCredential,
  saveCredential,
  updateCredentialInput,
  setCredentialExpanded
}: SourceFavoritesSettingsProps) {
  return (
    <>
      <div className="col-12 settings-section settings-section-flat text-foreground">
        <p className="text-muted-foreground text-sm mb-4">
          GoonCave finds the post each file came from and copies its tags. Searches send a small
          preview to Fluffle and, with a key, SauceNAO.
        </p>
        <div className="credential-grid mb-4">
          <div className="credential-col">
            <div className="border border-secondary rounded p-2 credential-card">
              <div className="flex justify-between items-center gap-2">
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
              <div className="flex justify-between items-center gap-2">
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
        <div className="source-progress-wrap mb-4">
          <div
            className="source-progress-bar border border-secondary bg-background"
            role="img"
            aria-label="Source target scan progress"
          >
            <div
              className="source-progress-segment bg-success"
              style={{ width: `${sourceProgressSegments.matched}%` }}
            />
            <div
              className="source-progress-segment bg-destructive"
              style={{ width: `${sourceProgressSegments.failed}%` }}
            />
            <div
              className="source-progress-segment source-progress-segment-pending"
              style={{ width: `${sourceProgressSegments.pending}%` }}
            />
          </div>
          <div className="source-progress-legend text-muted-foreground text-sm mt-2">
            <span className="source-progress-legend-item">
              <span className="source-progress-dot bg-success" />
              Target found ({count(sourceProgress.matched)})
            </span>
            <span className="source-progress-legend-item">
              <span className="source-progress-dot bg-destructive" />
              None after a week ({count(sourceProgress.failed)})
            </span>
            <span className="source-progress-legend-item">
              <span className="source-progress-dot source-progress-dot-pending" />
              In their first week ({count(sourceProgress.pending)})
            </span>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2 mt-2">
            <p className="text-sm" role="status">
              {targetSet.size === 0
                ? 'Choose a Target below to start searching.'
                : sourceProgress.queued > 0
                  ? `${count(sourceProgress.queued)} ${sourceProgress.queued === 1 ? 'file' : 'files'} left to search now`
                  : 'Nothing left to search now'}
            </p>
            <button
              type="button"
              className="btn btn-outline-light btn-sm"
              disabled={sourceProgress.failed === 0 || sourceState.loading}
              onClick={() => void searchAgain()}
            >
              Search again files without a source ({count(sourceProgress.failed)})
            </button>
          </div>
          <hr className="source-progress-separator" />
        </div>
        {sourceState.error ? (
          <div className="text-destructive mb-2">Error: {sourceState.error}</div>
        ) : null}
        {sources.length === 0 ? (
          <p className="text-muted-foreground">
            No enabled booru sources.{' '}
            <Link to="/app/settings/accounts" className="underline">Configure accounts</Link>
            {' '}to choose automatic targets.
          </p>
        ) : (
          <>
            <div className="flex flex-wrap gap-2 mb-4">
              <button
                className="btn btn-outline-light btn-sm"
                onClick={() => setAllDisplay(true)}
              >
                Show all
              </button>
              <button
                className="btn btn-outline-light btn-sm"
                onClick={() => setAllDisplay(false)}
              >
                Show none
              </button>
              <button
                className="btn btn-outline-light btn-sm"
                onClick={() => setAllTargets(true)}
              >
                Target all
              </button>
              <button
                className="btn btn-outline-light btn-sm"
                onClick={() => setAllTargets(false)}
              >
                Clear targets
              </button>
            </div>
            <div className="table-responsive">
              <table className="table table-dark table-sm align-middle mb-0">
                <thead>
                  <tr>
                    <th>Source</th>
                    <th className="text-center">
                      <span className="inline-flex items-center gap-1">Show <HelpPopover text={SHOW_HELP} /></span>
                    </th>
                    <th className="text-center">
                      <span className="inline-flex items-center gap-1">Target <HelpPopover text={TARGET_HELP} /></span>
                    </th>
                    <th className="text-right">
                      <span className="inline-flex items-center gap-1">Hits <HelpPopover text={HITS_HELP} /></span>
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {sources.map((source) => {
                    const displayChecked = displaySet.has(source.key);
                    const targetChecked = targetSet.has(source.key);
                    return (
                      <tr key={source.key}>
                        <td>{source.label}</td>
                        <td className="text-center">
                          <Switch
                            checked={displayChecked}
                            aria-label={`Show ${source.label} tags`}
                            onChange={() => toggleDisplaySource(source.key)}
                          />
                        </td>
                        <td className="text-center">
                          {canTargetSource(source.key) ? <Switch
                            checked={targetChecked}
                            aria-label={`Find ${source.label} sources automatically`}
                            onChange={() => toggleTargetSource(source.key)}
                          /> : source.key.toLowerCase() === 'wd14' ? (
                            <Link to="/app/settings/extra" className="text-xs underline">Set up in Extra</Link>
                          ) : <span className="text-xs text-muted-foreground">Added by hand</span>}
                        </td>
                        <td className="text-right text-muted-foreground">
                          {source.count}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </>
        )}
      </div>
    </>
  );
}
