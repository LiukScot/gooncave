import { historySince } from './historyPeriod';
import type { FillOptions, MergeSort } from './mergeStream';
import { collectSubscriptionPosts } from './subscriptionFeed';

import {
  api,
  type BooruSite,
  type ExplorePost,
  type ExploreSiteError,
  type ExploreSort,
  type ExploreWindow
} from '@/api';
import { flushReadQueue } from '@/features/read-marks/readQueue';

export const PAGE_SIZE = 40;
/**
 * How many pages one Load more may ask for. Sites ranked within a point of
 * each other release a post at a time; without a cap a search could keep
 * fetching, with one it costs at most this many requests.
 */
const MAX_FILL_ROUNDS = 5;
/** About two phone screens of tiles: a load that shows fewer keeps fetching, within its caps. */
const MIN_POSTS_PER_LOAD = 12;

/**
 * How the merged search asks each site for pages. `keep` decides whether a post joins the
 * results; `onSlowSite` hears of a site still answering, with a way to skip it, or of its end.
 */
export function mergeFillOptions({
  sort,
  limit,
  keep,
  siteById,
  tagQuery,
  popularWindow,
  popularDate,
  onSlowSite,
  signal
}: {
  sort: MergeSort;
  limit: number;
  keep: (post: ExplorePost) => boolean;
  siteById: ReadonlyMap<string, Pick<BooruSite, 'name' | 'engine'>>;
  tagQuery: string;
  popularWindow: ExploreWindow;
  popularDate: string;
  onSlowSite: FillOptions['onSlowSite'];
  signal: AbortSignal;
}): FillOptions {
  return {
    sort,
    limit,
    target: PAGE_SIZE,
    maxRounds: MAX_FILL_ROUNDS,
    minPosts: MIN_POSTS_PER_LOAD,
    keep,
    ownPageSize: (siteId) => siteById.get(siteId)?.engine === 'furaffinity',
    signal,
    onSlowSite,
    // A site error travels back as a rejection: to the merge, a site that
    // cannot answer and one that has run out are the same thing.
    fetchPage: async (siteId, page, requestSignal) => {
      const data = await api.explorePosts({
        tags: tagQuery.split(/[\s,]+/).filter(Boolean),
        sort,
        window: popularWindow,
        date: popularWindow === 'all' ? undefined : popularDate,
        siteIds: [siteId],
        page,
        limit,
        signal: requestSignal
      });
      if (data.siteErrors.length) {
        const [{ error, code }] = data.siteErrors;
        throw Object.assign(new Error(error), { code });
      }
      return data.posts;
    }
  };
}

/** The page after `cursor` of the History or Subscriptions feed, in one shape. */
export async function loadFeedPage({
  sort,
  cursor,
  siteIds,
  historyTags,
  historyPeriod,
  unread,
  keep,
  signal
}: {
  sort: Extract<ExploreSort, 'history' | 'subscribed'>;
  cursor: string | null;
  siteIds: string[];
  historyTags: string;
  historyPeriod: ExploreWindow;
  unread: boolean;
  keep: (post: ExplorePost) => boolean;
  signal: AbortSignal;
}) {
  if (sort === 'history') {
    const page = await api.readHistory({
      siteIds,
      cursor,
      limit: PAGE_SIZE,
      tags: historyTags,
      since: historySince(historyPeriod),
      signal
    });
    return {
      posts: page.posts.filter(keep),
      nextCursor: page.nextCursor,
      hasMore: page.nextCursor !== null,
      siteErrors: [],
      newestAt: null
    };
  }
  return collectSubscriptionPosts({
    cursor,
    target: PAGE_SIZE,
    signal,
    fetchPage: (pageCursor) =>
      api.exploreSubscriptions({
        siteIds,
        cursor: pageCursor ?? undefined,
        limit: PAGE_SIZE,
        unread,
        signal
      }),
    keep
  });
}

type SiteNames = ReadonlyMap<string, Pick<BooruSite, 'name'>>;

/** A merge's failed sites as the error list shows them, by name when the site is known. */
export const namedSiteErrors = (
  errors: { siteId: string; error: string; code?: string | null }[],
  siteById: SiteNames
): ExploreSiteError[] =>
  errors.map(({ siteId, error, code }) => ({
    siteId,
    siteName: siteById.get(siteId)?.name ?? siteId,
    error,
    code
  }));

export type SlowSite = { siteId: string; siteName: string; skip: () => void };

/** The slow sites after `siteId` reports: listed with its skip while slow, gone once it answers. */
export const withSlowSite = (
  current: SlowSite[],
  siteId: string,
  skip: (() => void) | null | undefined,
  siteById: SiteNames
): SlowSite[] => [
  ...current.filter((site) => site.siteId !== siteId),
  ...(skip ? [{ siteId, siteName: siteById.get(siteId)?.name ?? siteId, skip }] : [])
];

/**
 * Sends the read marks a new search depends on: the server filters unread posts and lists
 * History from the marks it has been told about. A no-op when nothing is queued.
 *
 * @returns false when `signal` aborted while they were sent
 */
export async function sendReadMarksFirst(
  sort: ExploreSort,
  unreadOnly: boolean,
  signal: AbortSignal
): Promise<boolean> {
  if (unreadOnly) {
    await flushReadQueue();
    if (signal.aborted) return false;
  }
  if (sort === 'history') await flushReadQueue('post');
  return !signal.aborted;
}
