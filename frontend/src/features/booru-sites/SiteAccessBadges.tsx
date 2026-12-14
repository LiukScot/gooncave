import { Check, Minus, TriangleAlert, X } from 'lucide-react';

import { ACCESS_FACETS, ACCESS_LABELS, stateWord } from './siteAccess';

import type { SiteAccess, SiteAccessState } from '@/api';

const ICONS = { ok: Check, missing: TriangleAlert, refused: X, unchecked: Minus };

/** The icon of a state; each state has its own shape, so colour is not the only signal. */
export function AccessIcon({ state }: { state: SiteAccessState }) {
  const Icon = ICONS[state.state];
  return <Icon className={`site-access-icon is-${state.state}`} aria-hidden="true" />;
}

/** One chip for each of read, favorites and login that the site has. */
export function SiteAccessBadges({ access }: { access: SiteAccess }) {
  return (
    <span className="flex flex-wrap gap-1">
      {ACCESS_FACETS.map((facet) => {
        const state = access[facet];
        if (!state) return null;
        return (
          <span key={facet} className={`site-access-chip is-${state.state}`}>
            <AccessIcon state={state} />
            {ACCESS_LABELS[facet]}
            <span className="visually-hidden">: {stateWord(state)}</span>
          </span>
        );
      })}
    </span>
  );
}
