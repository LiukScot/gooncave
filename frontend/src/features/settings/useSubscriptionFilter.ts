import { useState } from 'react';

import type { BooruSite, PoolSubscription } from '@/api';
import type { FilterChip } from '@/features/shell/SearchPanel';

type Followed = {
  tags: string[];
  artists: string[];
  /** The searches among `tags` that follow an artist. */
  artistSearches: ReadonlySet<string>;
  pools: PoolSubscription[];
  /** The sites where each followed entry has results. */
  siteHits: Readonly<Record<string, string[] | undefined>>;
  sites: BooruSite[];
};

/**
 * What the Subscriptions filter keeps: entries whose name holds `text`, with results on a site
 * that is not hidden. An entry without results anywhere stays only while no site is hidden.
 */
export function filterSubscriptions(followed: Followed, text: string, hiddenSites: ReadonlySet<string>) {
  const query = text.trim().toLowerCase();
  const matches = (name: string) => name.toLowerCase().includes(query);
  const shows = (entry: string) =>
    matches(entry) &&
    (hiddenSites.size === 0 ||
      followed.sites.some((site) => followed.siteHits[entry]?.includes(site.id) && !hiddenSites.has(site.id)));
  return {
    tags: followed.tags.filter((tag) => !followed.artistSearches.has(tag) && shows(tag)),
    artistSearches: followed.tags.filter((tag) => followed.artistSearches.has(tag) && shows(tag)),
    artists: followed.artists.filter(shows),
    pools: followed.pools.filter((pool) => matches(pool.name) && !hiddenSites.has(pool.siteId))
  };
}

/** The filter of the Subscriptions page: its text, the sites turned off, and the chips that clear them. */
export function useSubscriptionFilter(followed: Followed) {
  const [text, setText] = useState('');
  const [hiddenSites, setHiddenSites] = useState<ReadonlySet<string>>(new Set());
  const shownSites = followed.sites.filter((site) => !hiddenSites.has(site.id)).length;
  const chips: FilterChip[] = [];
  if (text.trim()) chips.push({ key: 'text', label: `“${text.trim()}”`, clear: () => setText('') });
  if (hiddenSites.size > 0) {
    chips.push({
      key: 'sites',
      label: `${shownSites} of ${followed.sites.length} sites`,
      clear: () => setHiddenSites(new Set())
    });
  }
  const toggleSite = (siteId: string) =>
    setHiddenSites((current) => {
      const next = new Set(current);
      if (!next.delete(siteId)) next.add(siteId);
      return next;
    });
  return {
    text,
    setText,
    hiddenSites,
    toggleSite,
    chips,
    shownSites,
    shown: filterSubscriptions(followed, text, hiddenSites)
  };
}
