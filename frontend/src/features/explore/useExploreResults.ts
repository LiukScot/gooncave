import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';

import {
  readExploreSnapshot,
  rememberExploreQuery,
  writeExploreSnapshot
} from './exploreSnapshot';
import { historySince } from './historyPeriod';
import {
  fillPages,
  openStreams,
  pageLimitForMerge,
  type FillOptions,
  type FillResult,
  type MergeSort,
  type SiteStream
} from './mergeStream';
import { explorePostKey } from './navSequence';
import { collectSubscriptionPosts } from './subscriptionFeed';
import { useNewSubscriptionPosts } from './useNewSubscriptionPosts';
import { withVisualMatches } from './visualMatch';

import {
  api,
  type BooruSite,
  type ExplorePost,
  type ExploreSiteError,
  type ExploreSort,
  type ExploreWindow
} from '@/api';
import { flushReadQueue, queueLoadedReads } from '@/features/read-marks/readQueue';
import { isBlacklisted } from '@/features/settings/blacklist';
import {
  EXPLORE_SCROLL_KEY,
  forgetListPlace,
  seedListPlace,
  takeListScrollY
} from '@/features/shell/windowScroll';
import { isOnline } from '@/lib/online';

const PAGE_SIZE = 40;
/**
 * How many pages one Load more may ask for. Sites ranked within a point of
 * each other release a post at a time; without a cap a search could keep
 * fetching, with one it costs at most this many requests.
 */
const MAX_FILL_ROUNDS = 5;
/** About two phone screens of tiles: a load that shows fewer keeps fetching, within its caps. */
const MIN_POSTS_PER_LOAD = 12;

/**
 * The results of the search on screen: the first page, Load more, the copy kept for the
 * reader's return, and the History and Subscriptions feeds that page with a cursor.
 */
export function useExploreResults({
  posts,
  setPosts,
  sort,
  tagQuery,
  popularWindow,
  popularDate,
  activeSiteIds,
  activeSiteKey,
  subscriptionKey,
  effectiveUnreadOnly,
  readTrackingEnabled,
  exploreStackDuplicates,
  duplicatesAvailable,
  favoriteEveryMatchedCopy,
  historyTags,
  historyPeriod,
  hiddenTags,
  siteById,
  sitesReady,
  forgetAutomaticFavorites,
  query
}: {
  posts: ExplorePost[];
  setPosts: Dispatch<SetStateAction<ExplorePost[]>>;
  sort: ExploreSort;
  tagQuery: string;
  popularWindow: ExploreWindow;
  popularDate: string;
  activeSiteIds: string[];
  activeSiteKey: string;
  subscriptionKey: string;
  effectiveUnreadOnly: boolean;
  readTrackingEnabled: boolean;
  exploreStackDuplicates: boolean;
  duplicatesAvailable: boolean;
  favoriteEveryMatchedCopy: boolean;
  historyTags: string;
  historyPeriod: ExploreWindow;
  hiddenTags: Set<string>;
  siteById: ReadonlyMap<string, Pick<BooruSite, 'name' | 'engine'>>;
  sitesReady: boolean;
  forgetAutomaticFavorites: () => void;
  /** The search to resume on return, saved when the view unmounts. */
  query: Parameters<typeof rememberExploreQuery>[0];
}) {
  /**
   * Whether this search actually dropped anything as read. Without it an empty
   * result would claim the reader had finished a search that simply found
   * nothing. Counted in a ref by the filter and published after each fill, so
   * the predicate stays a predicate.
   */
  const readHiddenCountRef = useRef(0);
  const [readHidden, setReadHidden] = useState(false);
  const postsRef = useRef(posts);
  useEffect(() => {
    postsRef.current = posts;
  }, [posts]);
  const [siteErrors, setSiteErrors] = useState<ExploreSiteError[]>([]);
  const [slowSites, setSlowSites] = useState<
    { siteId: string; siteName: string; skip: () => void }[]
  >([]);
  const [loading, setLoading] = useState(false);
  const [hasMore, setHasMore] = useState(false);

  const requestRef = useRef<AbortController | null>(null);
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

  const loadHistoryPage = useCallback(
    async (cursor: string | null, signal: AbortSignal) => {
      const page = await api.readHistory({
        siteIds: activeSiteIds,
        cursor,
        limit: PAGE_SIZE,
        tags: historyTags,
        since: historySince(historyPeriod),
        signal
      });
      return { posts: page.posts.filter(keepPost), nextCursor: page.nextCursor };
    },
    [activeSiteIds, keepPost, historyTags, historyPeriod]
  );

  const loadSubscriptionPosts = useCallback(
    (cursor: string | null, signal: AbortSignal) =>
      collectSubscriptionPosts({
        cursor,
        target: PAGE_SIZE,
        signal,
        fetchPage: (pageCursor) =>
          api.exploreSubscriptions({
            siteIds: activeSiteIds,
            cursor: pageCursor ?? undefined,
            limit: PAGE_SIZE,
            unread: effectiveUnreadOnly,
            signal
          }),
        keep: keepPost
      }),
    [activeSiteIds, effectiveUnreadOnly, keepPost]
  );

  /** Takes posts out of History; they count as unread again. */
  const removeFromHistory = useCallback(async (removed: ExplorePost[]) => {
    // A read mark still waiting in the queue would put a removed post straight back.
    await flushReadQueue('post');
    await api.removeHistory(removed.map(explorePostKey));
    const keys = new Set(removed.map(explorePostKey));
    setPosts((current) => current.filter((post) => !keys.has(explorePostKey(post))));
  }, [setPosts]);

  const fillOptions = useCallback(
    (signal: AbortSignal): FillOptions => ({
      sort: mergeSort,
      limit: remotePageLimit,
      target: PAGE_SIZE,
      maxRounds: MAX_FILL_ROUNDS,
      minPosts: MIN_POSTS_PER_LOAD,
      keep: keepPost,
      ownPageSize: (siteId) => siteById.get(siteId)?.engine === 'furaffinity',
      signal,
      onSlowSite: (siteId, skip) =>
        setSlowSites((current) => [
          ...current.filter((site) => site.siteId !== siteId),
          ...(skip
            ? [{ siteId, siteName: siteById.get(siteId)?.name ?? siteId, skip }]
            : [])
        ]),
      // A site error travels back as a rejection: to the merge, a site that
      // cannot answer and one that has run out are the same thing.
      fetchPage: async (siteId, page, requestSignal) => {
        const data = await api.explorePosts({
          tags: tagQuery.split(/[\s,]+/).filter(Boolean),
          sort: mergeSort,
          window: popularWindow,
          date: popularWindow === 'all' ? undefined : popularDate,
          siteIds: [siteId],
          page,
          limit: remotePageLimit,
          signal: requestSignal
        });
        if (data.siteErrors.length) {
          const [{ error, code }] = data.siteErrors;
          throw Object.assign(new Error(error), { code });
        }
        return data.posts;
      }
    }),
    [
      keepPost,
      mergeSort,
      popularDate,
      popularWindow,
      remotePageLimit,
      siteById,
      tagQuery
    ]
  );

  const preparePosts = useCallback(
    (next: ExplorePost[], earlier: ExplorePost[], signal: AbortSignal) =>
      duplicatesAvailable && exploreStackDuplicates && isOnline()
        ? withVisualMatches(next, earlier, signal)
        : Promise.resolve(next),
    [exploreStackDuplicates, duplicatesAvailable]
  );

  const applyResult = useCallback(
    (result: FillResult, preparedPosts: ExplorePost[]) => {
      streamsRef.current = result.streams;
      setPosts((prev) => [...prev, ...preparedPosts]);
      setSiteErrors((prev) => [
        ...prev,
        ...result.errors.map(({ siteId, error, code }) => ({
          siteId,
          siteName: siteById.get(siteId)?.name ?? siteId,
          error,
          code
        }))
      ]);
      setHasMore(result.hasMore);
      setReadHidden(readHiddenCountRef.current > 0);
    },
    [setPosts, siteById]
  );

  const reload = useCallback(async () => {
    // A newer search must win: the old one is aborted rather than left to
    // land late and overwrite the list the user is now looking at.
    requestRef.current?.abort();
    const controller = new AbortController();
    requestRef.current = controller;
    streamsRef.current = new Map();
    subscriptionCursorRef.current = null;
    setSubscriptionNewestAt(null);
    seenRef.current = { keys: new Set() };
    forgetAutomaticFavorites();
    readHiddenCountRef.current = 0;
    setReadHidden(false);
    setPosts([]);
    setSiteErrors([]);
    setHasMore(false);
    setLoading(true);
    // Same reason as the gallery: the server filters on marks it has been
    // told about, so a search started seconds after a scroll has to wait for
    // them. A no-op when nothing is queued.
    if (effectiveUnreadOnly) {
      await flushReadQueue();
      if (controller.signal.aborted) return;
    }
    if (sort === 'history') {
      // History lists what the server has been told, so the last marks go first.
      await flushReadQueue('post');
      if (controller.signal.aborted) return;
      try {
        const first = await loadHistoryPage(null, controller.signal);
        if (controller.signal.aborted) return;
        subscriptionCursorRef.current = first.nextCursor;
        const prepared = await preparePosts(first.posts, [], controller.signal);
        // An aborted match still resolves, and a newer search's list must not take these posts.
        if (controller.signal.aborted) return;
        setPosts(prepared);
        setHasMore(first.nextCursor !== null);
      } catch (error) {
        if (controller.signal.aborted) return;
        setSiteErrors([
          {
            siteId: 'history',
            siteName: 'History',
            error: error instanceof Error ? error.message : String(error)
          }
        ]);
      }
      setLoading(false);
      return;
    }
    if (!activeSiteIds.length) {
      setLoading(false);
      return;
    }
    if (sort === 'subscribed') {
      try {
        const first = await loadSubscriptionPosts(null, controller.signal);
        if (controller.signal.aborted) return;
        subscriptionCursorRef.current = first.nextCursor;
        setSubscriptionNewestAt(first.newestAt);
        const prepared = await preparePosts(first.posts, [], controller.signal);
        if (controller.signal.aborted) return;
        setPosts(prepared);
        setSiteErrors(first.siteErrors);
        setHasMore(first.hasMore);
      } catch (error) {
        if (controller.signal.aborted) return;
        setSiteErrors([
          {
            siteId: 'subscriptions',
            siteName: 'Subscriptions',
            error: error instanceof Error ? error.message : String(error)
          }
        ]);
      }
      setLoading(false);
      return;
    }
    const result = await openStreams(
      activeSiteIds,
      fillOptions(controller.signal)
    );
    if (controller.signal.aborted) return;
    const prepared = await preparePosts(result.posts, [], controller.signal);
    if (controller.signal.aborted) return;
    applyResult(result, prepared);
    setLoading(false);
  }, [
    setPosts,
    activeSiteIds,
    applyResult,
    fillOptions,
    forgetAutomaticFavorites,
    loadHistoryPage,
    loadSubscriptionPosts,
    preparePosts,
    sort,
    effectiveUnreadOnly
  ]);

  const newSubscriptionPosts = useNewSubscriptionPosts(
    sort === 'subscribed' ? subscriptionNewestAt : null,
    activeSiteIds,
    effectiveUnreadOnly
  );

  /** Identity of the search on screen — exactly what a reload depends on. */
  const searchKey = [
    tagQuery,
    sort,
    popularWindow,
    popularDate,
    activeSiteKey,
    subscriptionKey,
    effectiveUnreadOnly ? 'unread' : 'all',
    exploreStackDuplicates ? 'stacked' : 'separate',
    favoriteEveryMatchedCopy ? 'favorite-matches' : 'leave-matches',
    sort === 'history' ? `${historyTags}\u0001${historyPeriod}` : ''
  ].join('\u0000');

  // Wait for the site list and the blacklist before the first fetch: without
  // the sites it would search none, without the blacklist it would show what
  // the blacklist is there to hide.
  //
  // The reader coming back from another page is served from the snapshot
  // instead: same posts, same place in them, and Load more carrying on from
  // where it stopped rather than from page one. Only the search this mount
  // opened on is restorable — changing the search is always a real reload.
  //
  // Keyed by search rather than by a "first run" flag: StrictMode runs every
  // effect twice in development, and a flag the first pass consumed left the
  // second one reloading over the results it had just restored.
  const servedKeyRef = useRef<string | null>(null);
  useEffect(() => {
    if (!sitesReady) return;
    if (servedKeyRef.current === searchKey) return;
    const snapshot =
      servedKeyRef.current === null ? readExploreSnapshot(searchKey) : null;
    servedKeyRef.current = searchKey;
    if (snapshot) {
      // Load more needs a live controller, and this mount has none yet.
      requestRef.current = new AbortController();
      streamsRef.current = snapshot.streams;
      subscriptionCursorRef.current = snapshot.subscriptionCursor;
      setSubscriptionNewestAt(snapshot.subscriptionNewestAt);
      seenRef.current = snapshot.seen;
      setPosts(snapshot.posts);
      setSiteErrors(snapshot.siteErrors);
      setHasMore(snapshot.hasMore);
      setLoading(false);
      seedListPlace(EXPLORE_SCROLL_KEY, snapshot.scrollY);
      return;
    }
    forgetListPlace(EXPLORE_SCROLL_KEY);
    void reload();
    // `reload` also changes with data that must not search again; `searchKey` says what must.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sitesReady, searchKey]);

  const isHistory = sort === 'history';
  // Kept in a ref because the unmount cleanup below would otherwise close
  // over whatever these were on first render.
  const latestRef = useRef({
    searchKey,
    isHistory,
    query,
    posts,
    siteErrors,
    hasMore,
    subscriptionNewestAt
  });
  latestRef.current = {
    searchKey,
    isHistory,
    query,
    posts,
    siteErrors,
    hasMore,
    subscriptionNewestAt
  };

  useEffect(
    () => () => {
      requestRef.current?.abort();
      // The search this mount served is forgotten along with the request, so
      // that StrictMode's simulated remount runs it again rather than
      // skipping it and leaving the view loading a request it just aborted.
      servedKeyRef.current = null;
      const latest = latestRef.current;
      const scrollY = takeListScrollY(EXPLORE_SCROLL_KEY);
      rememberExploreQuery(latest.query);
      // An empty list is not worth coming back to, and would only stop the
      // next visit from searching.
      if (!latest.posts.length) return;
      writeExploreSnapshot({
        key: latest.searchKey,
        isHistory: latest.isHistory,
        posts: latest.posts,
        siteErrors: latest.siteErrors,
        hasMore: latest.hasMore,
        streams: streamsRef.current,
        subscriptionCursor: subscriptionCursorRef.current,
        subscriptionNewestAt: latest.subscriptionNewestAt,
        seen: seenRef.current,
        scrollY
      });
    },
    []
  );

  const loadMore = useCallback(async (): Promise<ExplorePost[]> => {
    if (loading) return [];
    // Makes its own controller when there is no live one. There isn't after
    // results were restored from the snapshot, and there isn't in
    // development, where StrictMode runs the unmount cleanup — which aborts
    // it — once before the view has really settled. A click here is proof
    // the view is mounted, so a fresh controller is always the right answer.
    let controller = requestRef.current;
    if (!controller || controller.signal.aborted) {
      controller = new AbortController();
      requestRef.current = controller;
    }
    setLoading(true);
    try {
      if (!(await flushReadQueue('post'))) {
        throw new Error('Could not mark the loaded posts as read. Try again.');
      }
      if (sort === 'history') {
        const page = await loadHistoryPage(
          subscriptionCursorRef.current,
          controller.signal
        );
        if (controller.signal.aborted) return [];
        subscriptionCursorRef.current = page.nextCursor;
        const prepared = await preparePosts(page.posts, postsRef.current, controller.signal);
        if (controller.signal.aborted) return [];
        setPosts((current) => [...current, ...prepared]);
        setHasMore(page.nextCursor !== null);
        return page.posts;
      }
      if (sort === 'subscribed') {
        const result = await loadSubscriptionPosts(
          subscriptionCursorRef.current,
          controller.signal
        );
        if (controller.signal.aborted) return [];
        subscriptionCursorRef.current = result.nextCursor;
        const prepared = await preparePosts(result.posts, postsRef.current, controller.signal);
        if (controller.signal.aborted) return [];
        setPosts((current) => [...current, ...prepared]);
        setSiteErrors((current) => [...current, ...result.siteErrors]);
        setHasMore(result.hasMore);
        return result.posts;
      }
      const result = await fillPages(
        streamsRef.current,
        fillOptions(controller.signal)
      );
      if (controller.signal.aborted) return [];
      const prepared = await preparePosts(result.posts, postsRef.current, controller.signal);
      if (controller.signal.aborted) return [];
      applyResult(result, prepared);
      return result.posts;
    } catch (error) {
      if (!controller.signal.aborted) {
        setSiteErrors((current) => [
          ...current,
          {
            siteId: 'load-more',
            siteName:
              sort === 'subscribed'
                ? 'Subscriptions'
                : sort === 'history'
                  ? 'History'
                  : 'Explore',
            error: error instanceof Error ? error.message : String(error)
          }
        ]);
      }
      return [];
    } finally {
      if (!controller.signal.aborted) setLoading(false);
    }
  }, [
    setPosts,
    applyResult,
    fillOptions,
    loadHistoryPage,
    loadSubscriptionPosts,
    loading,
    preparePosts,
    sort
  ]);

  const markLoadedRead = useCallback(() => {
    if (!readTrackingEnabled) return;
    queueLoadedReads('Mark as read', posts);
    setPosts([]);
    setReadHidden(true);
  }, [posts, readTrackingEnabled, setPosts]);

  return {
    siteErrors,
    slowSites,
    loading,
    hasMore,
    readHidden,
    reload,
    loadMore,
    removeFromHistory,
    newSubscriptionPosts,
    markLoadedRead
  };
}
