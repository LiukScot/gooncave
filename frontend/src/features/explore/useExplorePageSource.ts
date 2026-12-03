import { useCallback, useRef, useState } from 'react';

import {
  loadFeedPage,
  mergeFillOptions,
  namedSiteErrors,
  PAGE_SIZE,
  withSlowSite,
  type SlowSite
} from './exploreFill';
import type { ExploreSnapshot } from './exploreSnapshot';
import {
  fillPages,
  openStreams,
  pageLimitForMerge,
  type FillOptions,
  type MergeSort,
  type SiteStream
} from './mergeStream';
import { explorePostKey } from './navSequence';
import { withVisualMatches } from './visualMatch';

import type { BooruSite, ExplorePost, ExploreSiteError, ExploreSort, ExploreWindow } from '@/api';
import { isBlacklisted } from '@/features/settings/blacklist';
import { isOnline } from '@/lib/online';

/** History and Subscriptions are feeds that page with a cursor; every other sort merges the sites. */
const isFeed = (sort: ExploreSort): sort is 'history' | 'subscribed' => sort === 'history' || sort === 'subscribed';

/** One page of results as the grid takes it: the posts found, and those prepared to show. */
export type LoadedPage = {
  posts: ExplorePost[];
  prepared: ExplorePost[];
  siteErrors: ExploreSiteError[];
  hasMore: boolean;
};

/** Where a search has got to: each site's place, the feed cursor and the posts already offered. */
export type SearchProgress = Pick<ExploreSnapshot, 'streams' | 'subscriptionCursor' | 'seen'>;

/**
 * Where the pages of the search on screen come from, and how far it has got: each site's place
 * in the merged ranking, or the cursor of the History and Subscriptions feeds, and the posts
 * already offered so none shows twice.
 */
export function useExplorePageSource({
  sort,
  tagQuery,
  popularWindow,
  popularDate,
  activeSiteIds,
  effectiveUnreadOnly,
  exploreStackDuplicates,
  duplicatesAvailable,
  historyTags,
  historyPeriod,
  hiddenTags,
  siteById
}: {
  sort: ExploreSort;
  tagQuery: string;
  popularWindow: ExploreWindow;
  popularDate: string;
  activeSiteIds: string[];
  effectiveUnreadOnly: boolean;
  exploreStackDuplicates: boolean;
  duplicatesAvailable: boolean;
  historyTags: string;
  historyPeriod: ExploreWindow;
  hiddenTags: Set<string>;
  siteById: ReadonlyMap<string, Pick<BooruSite, 'name' | 'engine'>>;
}) {
  /**
   * Whether this search actually dropped anything as read. Without it an empty
   * result would claim the reader had finished a search that simply found
   * nothing. Counted in a ref by the filter and published after each fill, so
   * the predicate stays a predicate.
   */
  const readHiddenCountRef = useRef(0);
  const [slowSites, setSlowSites] = useState<SlowSite[]>([]);
  /** Where each site has got to in the merged ranking. */
  const streamsRef = useRef<Map<string, SiteStream>>(new Map());
  /** Where Subscribed or History carries on: both are one feed with a cursor. */
  const subscriptionCursorRef = useRef<string | null>(null);
  /** Sort date of the newest post shown in Subscriptions; posts synced above it are counted. */
  const [subscriptionNewestAt, setSubscriptionNewestAt] = useState<number | null>(null);
  /** Buffered or already shown, so no site contributes the same post twice. */
  const seenRef = useRef({ keys: new Set<string>() });

  const mergeSort: MergeSort =
    sort === 'subscribed' || sort === 'history' ? 'new' : sort;
  const remotePageLimit = pageLimitForMerge(
    mergeSort,
    PAGE_SIZE,
    activeSiteIds.length,
    effectiveUnreadOnly
  );

  /**
   * Whether a post joins the buffer — and, as a side effect, the record that
   * it was offered. Every sort drops repeats of one site's post while keeping
   * copies from different sites.
   */
  const keepPost = useCallback(
    (post: ExplorePost) => {
      const key = explorePostKey(post);
      const seen = seenRef.current;
      if (seen.keys.has(key)) return false;
      seen.keys.add(key);
      // Recorded as offered either way, so a post dropped here cannot come
      // back from another site's page or a later one.
      if (effectiveUnreadOnly && post.read) {
        readHiddenCountRef.current += 1;
        return false;
      }
      return !isBlacklisted(post.tags, hiddenTags);
    },
    [effectiveUnreadOnly, hiddenTags]
  );

  /** The page after `cursor` of the History or Subscriptions feed on screen. */
  const loadFeed = useCallback(
    (cursor: string | null, signal: AbortSignal) =>
      loadFeedPage({
        sort: sort === 'history' ? 'history' : 'subscribed',
        cursor,
        siteIds: activeSiteIds,
        historyTags,
        historyPeriod,
        unread: effectiveUnreadOnly,
        keep: keepPost,
        signal
      }),
    [activeSiteIds, effectiveUnreadOnly, historyPeriod, historyTags, keepPost, sort]
  );

  const fillOptions = useCallback(
    (signal: AbortSignal): FillOptions =>
      mergeFillOptions({
        sort: mergeSort,
        limit: remotePageLimit,
        keep: keepPost,
        siteById,
        tagQuery,
        popularWindow,
        popularDate,
        onSlowSite: (siteId, skip) =>
          setSlowSites((current) => withSlowSite(current, siteId, skip, siteById)),
        signal
      }),
    [keepPost, mergeSort, popularDate, popularWindow, remotePageLimit, siteById, tagQuery]
  );

  const preparePosts = useCallback(
    (next: ExplorePost[], earlier: ExplorePost[], signal: AbortSignal) =>
      duplicatesAvailable && exploreStackDuplicates && isOnline()
        ? withVisualMatches(next, earlier, signal)
        : Promise.resolve(next),
    [exploreStackDuplicates, duplicatesAvailable]
  );

  /**
   * The next page of the search, the first one when `first`, with its posts prepared for the
   * grid; null once `signal` aborted. Moves the feed cursor or the site streams on.
   */
  const fetchPage = useCallback(
    async (first: boolean, earlier: ExplorePost[], signal: AbortSignal): Promise<LoadedPage | null> => {
      if (isFeed(sort)) {
        const page = await loadFeed(first ? null : subscriptionCursorRef.current, signal);
        if (signal.aborted) return null;
        subscriptionCursorRef.current = page.nextCursor;
        if (first) setSubscriptionNewestAt(page.newestAt);
        // An aborted match still resolves, and a newer search's list must not take these posts.
        const prepared = await preparePosts(page.posts, earlier, signal);
        return signal.aborted ? null : { ...page, prepared };
      }
      const options = fillOptions(signal);
      const result = first
        ? await openStreams(activeSiteIds, options)
        : await fillPages(streamsRef.current, options);
      if (signal.aborted) return null;
      const prepared = await preparePosts(result.posts, earlier, signal);
      if (signal.aborted) return null;
      streamsRef.current = result.streams;
      return {
        posts: result.posts,
        prepared,
        hasMore: result.hasMore,
        siteErrors: namedSiteErrors(result.errors, siteById)
      };
    },
    [activeSiteIds, fillOptions, loadFeed, preparePosts, siteById, sort]
  );

  /** Starts the search over: no site has a place, no post was offered. */
  const reset = useCallback(() => {
    streamsRef.current = new Map();
    subscriptionCursorRef.current = null;
    setSubscriptionNewestAt(null);
    seenRef.current = { keys: new Set() };
    readHiddenCountRef.current = 0;
  }, []);

  /** Carries on from where a search kept for the reader's return had got to. */
  const restore = useCallback(
    (snapshot: SearchProgress & Pick<ExploreSnapshot, 'subscriptionNewestAt'>) => {
      streamsRef.current = snapshot.streams;
      subscriptionCursorRef.current = snapshot.subscriptionCursor;
      setSubscriptionNewestAt(snapshot.subscriptionNewestAt);
      seenRef.current = snapshot.seen;
    },
    []
  );

  const progress = useCallback(
    (): SearchProgress => ({
      streams: streamsRef.current,
      subscriptionCursor: subscriptionCursorRef.current,
      seen: seenRef.current
    }),
    []
  );

  /** Whether the search dropped any post as read so far. */
  const hidRead = useCallback(() => readHiddenCountRef.current > 0, []);

  return { fetchPage, reset, restore, progress, hidRead, subscriptionNewestAt, slowSites };
}
