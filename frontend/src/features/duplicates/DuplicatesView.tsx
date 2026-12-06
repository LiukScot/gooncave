import { Link } from '@tanstack/react-router';
import { AlertTriangle, LoaderCircle } from 'lucide-react';

import type { DuplicateSettings } from '@/api';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';

export type DuplicateChoice = 'off' | NonNullable<DuplicateSettings['style']>;

type ProviderOption = { key: string; label: string; url: string };

export interface DuplicatesViewProps {
  loading: boolean;
  error: string | null;
  providers: ProviderOption[];
  choice: DuplicateChoice;
  chosenSites: string[];
  /** The chosen sites differ from the saved ones, so they wait for Keep these sites. */
  sitesUnsaved: boolean;
  saving: boolean;
  running: boolean;
  runError: string | null;
  choose: (choice: DuplicateChoice) => void;
  toggleSite: (site: string) => void;
  saveSites: () => void;
  retry: () => void;
  retryPending: boolean;
}

const CHOICES: { value: DuplicateChoice; title: string; description?: string }[] = [
  { value: 'off', title: 'Do nothing' },
  { value: 'favorite_all', title: 'Keep every favorite', description: 'Favorite it on every site, keep one file' },
  { value: 'preferred_only', title: 'Keep chosen sites only', description: 'Unfavorite it elsewhere' }
];

export function DuplicatesView(props: DuplicatesViewProps) {
  if (props.loading) return <p role="status">Loading duplicate settings…</p>;

  return (
    <div className="duplicate-handling-page">
      <p id="duplicate-choice-label" className="duplicate-intro">When the same picture shows up more than once:</p>
      <div className="list-group" role="radiogroup" aria-labelledby="duplicate-choice-label">
        {CHOICES.map((option) => (
          <label key={option.value} className="list-group-item duplicate-choice">
            <input type="radio" className="form-check-input" name="duplicate-choice" value={option.value}
              checked={props.choice === option.value} disabled={props.saving}
              onChange={() => props.choose(option.value)} />
            <span className="min-w-0">
              <span className="block">{option.title}</span>
              {option.description ? <span className="block text-muted-foreground text-sm">{option.description}</span> : null}
            </span>
          </label>
        ))}
        {props.choice === 'preferred_only' ? (
          <div className="list-group-item duplicate-sites">
            {props.providers.length === 0 ? (
              <p className="text-muted-foreground text-sm">
                No booru sites yet, so there is nothing to choose. <Link to="/app/settings/accounts">Add a site ›</Link>
              </p>
            ) : null}
            <div className="btn-group panel-choice" role="group" aria-label="Sites where favorites stay">
              {props.providers.map((site) => {
                const pressed = props.chosenSites.includes(site.key);
                return (
                  <button key={site.key} type="button" aria-pressed={pressed} disabled={props.saving}
                    className={`btn btn-${pressed ? 'primary' : 'outline-light'}`}
                    onClick={() => props.toggleSite(site.key)}>
                    <SiteLogo url={site.url} className="duplicate-site-logo" />
                    <span className="truncate">{site.label}</span>
                  </button>
                );
              })}
            </div>
            {props.providers.length === 0 ? null : props.chosenSites.length === 0 ? (
              <p className="text-muted-foreground text-sm">Choose at least one site.</p>
            ) : props.sitesUnsaved ? (
              <button type="button" className="btn btn-primary btn-sm" disabled={props.saving} onClick={props.saveSites}>
                {props.saving ? 'Keeping these sites…' : 'Keep these sites'}
              </button>
            ) : null}
          </div>
        ) : null}
      </div>

      {props.running ? (
        <p className="duplicate-status" role="status"><LoaderCircle aria-hidden="true" className="animate-spin" /> Looking for copies…</p>
      ) : null}
      {props.runError ? (
        <div className="duplicate-error" role="alert">
          <AlertTriangle aria-hidden="true" />
          <span>Some copies were not handled: {props.runError}</span>
          <button type="button" className="btn btn-outline-light btn-sm" onClick={props.retry} disabled={props.retryPending}>
            {props.retryPending ? 'Trying again…' : 'Try again'}
          </button>
        </div>
      ) : null}
      {props.error ? (
        <div className="duplicate-error" role="alert">
          <AlertTriangle aria-hidden="true" />
          <span>{props.error}</span>
        </div>
      ) : null}
    </div>
  );
}
