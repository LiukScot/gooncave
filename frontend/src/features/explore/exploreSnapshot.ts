import type { SiteStream } from './mergeStream';

import {
  LIBRARY_SITE_ID,
  type ExplorePost,
  type ExploreSiteError,
  type ExploreSort,
  type ExploreWindow
} from '@/api';

/**
 * What explore looked like when the reader last left it.
 *
 * Leaving the page unmounts the view, and its results live in component
 * state, so without this a trip to the gallery and back costs the whole list
 * — and with it the place the reader had scrolled to, which is the part they
 * actually notice. Restoring the scroll alone would be meaningless: there
 * has to be a list under it to scroll through.
 *
 * A module-level value rather than a store: nothing renders off it. It is
 * read once when the view mounts and written once when it goes away, and it
 * deliberately does not survive a reload — a fresh page is a fresh search.
 */

/** Everything that decides what explore searches for. */
export type ExploreQuery = {
  tagInput: string;
  tagQuery: string;
  /** The order Explore itself shows. A feed comes from the URL instead. */
  sort: ExploreSort;
  popularWindow: ExploreWindow;
  popularDate: string;
  disabledSiteIds: string[];
};

export type ExploreSnapshot = {
  isHistory?: boolean;
  /**
   * The search these results answer. Rebuilt on the way back in and
   * compared, so results can never be shown under a different search.
   */
  key: string;
  posts: ExplorePost[];
  siteErrors: ExploreSiteError[];
  hasMore: boolean;
  /** Where each site had got to, so Load more carries on where it stopped. */
  streams: Map<string, SiteStream>;
  /** Opaque next page for the Subscribed feed. */
  subscriptionCursor: string | null;
  /** Sort date of the newest Subscribed post shown, so posts synced above it are still counted. */
  subscriptionNewestAt: number | null;
  /** Posts already offered, so a resumed search shows none of them twice. */
  seen: { keys: Set<string> };
  scrollY: number;
};

/** The parts of a search key, in its order: names safe to log, as they never carry a search. */
const KEY_PARTS = [
  'search',
  'order',
  'period',
  'date',
  'sites',
  'subscriptions',
  'unread only',
  'stacking',
  'favorite matches',
  'History filter'
];

/** The names of the parts in which two search keys differ. */
export const searchKeyChanges = (before: string, after: string): string[] => {
  const [a, b] = [before.split('\u0000'), after.split('\u0000')];
  return KEY_PARTS.filter((_, index) => a[index] !== b[index]);
};

/** Why opening `key` does not show saved results, for the log; null when it does. */
export const whyNoSnapshot = (key: string): string | null => {
  if (!snapshot) return 'no results were saved';
  if (snapshot.key === key) return null;
  return `the saved results answer another search (${searchKeyChanges(snapshot.key, key).join(', ')})`;
};

/** The search on screen as a snapshot key: everything a reload depends on, and nothing else. */
export const exploreSearchKey = (search: {
  tagQuery: string;
  sort: ExploreSort;
  popularWindow: ExploreWindow;
  popularDate: string;
  activeSiteKey: string;
  subscriptionKey: string;
  unreadOnly: boolean;
  stackDuplicates: boolean;
  favoriteEveryMatchedCopy: boolean;
  historyTags: string;
  historyPeriod: ExploreWindow;
}): string =>
  [
    search.tagQuery,
    search.sort,
    search.popularWindow,
    search.popularDate,
    search.activeSiteKey,
    search.subscriptionKey,
    search.unreadOnly ? 'unread' : 'all',
    search.stackDuplicates ? 'stacked' : 'separate',
    search.favoriteEveryMatchedCopy ? 'favorite-matches' : 'leave-matches',
    search.sort === 'history' ? `${search.historyTags}\u0001${search.historyPeriod}` : ''
  ].join('\u0000');

let snapshot: ExploreSnapshot | null = null;
// Kept apart from the results: a search with nothing to show (still loading,
// no matches, an empty Subscribed feed) is still the one to come back to.
let query: ExploreQuery | null = null;

export const rememberExploreQuery = (next: ExploreQuery): void => {
  query = next;
};

export const writeExploreSnapshot = (next: ExploreSnapshot | null): void => {
  snapshot = next;
};

/** The stored results, but only when they answer the search being opened. */
export const readExploreSnapshot = (key: string): ExploreSnapshot | null =>
  snapshot?.key === key ? snapshot : null;

/** A saved History list that lacks a file just opened is out of date; one that has it keeps the reader's place. */
export const forgetHistoryWithout = (fileId: string): void => {
  const holdsFile = snapshot?.posts.some(
    (post) => post.siteId === LIBRARY_SITE_ID && post.remoteId === fileId
  );
  if (snapshot?.isHistory && !holdsFile) snapshot = null;
};

/** The search a mounting view should open on, when there is one to resume. */
export const readExploreQuery = (): ExploreQuery | null => query;
