import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';

import { sendReadMarksFirst } from './exploreFill';
import { exploreSearchKey, readExploreSnapshot, searchKeyChanges, whyNoSnapshot, type ExploreQuery } from './exploreSnapshot';
import { explorePostKey } from './navSequence';
import { useExplorePageSource, type LoadedPage } from './useExplorePageSource';
import { useExploreSnapshotOnLeave } from './useExploreSnapshotOnLeave';
import { useNewSubscriptionPosts } from './useNewSubscriptionPosts';

import {
  api,
  type BooruSite,
  type ExplorePost,
  type ExploreSiteError,
  type ExploreSort,
  type ExploreWindow
} from '@/api';
import { flushReadQueue, queueLoadedReads } from '@/features/read-marks/readQueue';
import {
  EXPLORE_SCROLL_KEY,
  forgetListPlace,
  seedListPlace
} from '@/features/shell/windowScroll';
import { logDeveloper } from '@/lib/windowErrorLog';

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

const feedName = (sort: ExploreSort) =>
  sort === 'subscribed' ? 'Subscriptions' : sort === 'history' ? 'History' : 'Explore';

/** Where a search's own failure is reported from, beside the sites' errors. */
const sourceId = (sort: ExploreSort) =>
  sort === 'subscribed' ? 'subscriptions' : sort === 'history' ? 'history' : 'explore';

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
  query: ExploreQuery;
}) {
  const [readHidden, setReadHidden] = useState(false);
  const postsRef = useRef(posts);
  useEffect(() => {
    postsRef.current = posts;
  }, [posts]);
  const [siteErrors, setSiteErrors] = useState<ExploreSiteError[]>([]);
  const [loading, setLoading] = useState(false);
  const [hasMore, setHasMore] = useState(false);
  const requestRef = useRef<AbortController | null>(null);
  const source = useExplorePageSource({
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
  });
  const { fetchPage, hidRead, subscriptionNewestAt } = source;

  /** Takes posts out of History; they count as unread again. */
  const removeFromHistory = useCallback(async (removed: ExplorePost[]) => {
    // A read mark still waiting in the queue would put a removed post straight back.
    await flushReadQueue('post');
    await api.removeHistory(removed.map(explorePostKey));
    const keys = new Set(removed.map(explorePostKey));
    setPosts((current) => current.filter((post) => !keys.has(explorePostKey(post))));
  }, [setPosts]);

  const showPage = useCallback(
    (page: LoadedPage) => {
      setPosts((current) => [...current, ...page.prepared]);
      if (page.siteErrors.length) setSiteErrors((current) => [...current, ...page.siteErrors]);
      setHasMore(page.hasMore);
      setReadHidden(hidRead());
    },
    [hidRead, setPosts]
  );

  const reload = useCallback(async () => {
    // A newer search must win: the old one is aborted rather than left to
    // land late and overwrite the list the user is now looking at.
    requestRef.current?.abort();
    const controller = new AbortController();
    requestRef.current = controller;
    source.reset();
    forgetAutomaticFavorites();
    setReadHidden(false);
    setPosts([]);
    setSiteErrors([]);
    setHasMore(false);
    setLoading(true);
    if (!(await sendReadMarksFirst(sort, effectiveUnreadOnly, controller.signal))) return;
    if (sort !== 'history' && !activeSiteIds.length) {
      setLoading(false);
      return;
    }
    try {
      const page = await fetchPage(true, [], controller.signal);
      if (!page) return;
      showPage(page);
    } catch (error) {
      if (controller.signal.aborted) return;
      setSiteErrors([{ siteId: sourceId(sort), siteName: feedName(sort), error: errorMessage(error) }]);
    }
    setLoading(false);
  }, [setPosts, activeSiteIds, fetchPage, forgetAutomaticFavorites, showPage, sort, effectiveUnreadOnly, source]);

  const newSubscriptionPosts = useNewSubscriptionPosts(
    sort === 'subscribed' ? subscriptionNewestAt : null,
    activeSiteIds,
    effectiveUnreadOnly
  );

  /** Identity of the search on screen — exactly what a reload depends on. */
  const searchKey = exploreSearchKey({
    tagQuery,
    sort,
    popularWindow,
    popularDate,
    activeSiteKey,
    subscriptionKey,
    unreadOnly: effectiveUnreadOnly,
    stackDuplicates: exploreStackDuplicates,
    favoriteEveryMatchedCopy,
    historyTags,
    historyPeriod
  });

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
    const previous = servedKeyRef.current;
    const snapshot = previous === null ? readExploreSnapshot(searchKey) : null;
    servedKeyRef.current = searchKey;
    if (!snapshot) {
      const navigation = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
      logDeveloper(
        `${feedName(sort)} loads from the first page: ${
          previous === null
            ? whyNoSnapshot(searchKey)
            : `the search changed (${searchKeyChanges(previous, searchKey).join(', ')})`
        }. The page started ${Math.round(performance.now() / 1000)} s ago by ${navigation?.type ?? 'unknown'}.`
      );
    }
    if (snapshot) {
      // Load more needs a live controller, and this mount has none yet.
      requestRef.current = new AbortController();
      source.restore(snapshot);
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

  useExploreSnapshotOnLeave(
    {
      searchKey,
      isHistory: sort === 'history',
      query,
      posts,
      siteErrors,
      hasMore,
      subscriptionNewestAt
    },
    () => {
      requestRef.current?.abort();
      // The search this mount served is forgotten along with the request, so
      // that StrictMode's simulated remount runs it again rather than
      // skipping it and leaving the view loading a request it just aborted.
      servedKeyRef.current = null;
      return source.progress();
    }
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
      const page = await fetchPage(false, postsRef.current, controller.signal);
      if (!page) return [];
      showPage(page);
      return page.posts;
    } catch (error) {
      if (!controller.signal.aborted) {
        setSiteErrors((current) => [
          ...current,
          {
            siteId: 'load-more',
            siteName: feedName(sort),
            error: errorMessage(error)
          }
        ]);
      }
      return [];
    } finally {
      if (!controller.signal.aborted) setLoading(false);
    }
  }, [fetchPage, loading, showPage, sort]);

  const markLoadedRead = useCallback(() => {
    if (!readTrackingEnabled) return;
    queueLoadedReads('Mark as read', posts);
    setPosts([]);
    setReadHidden(true);
  }, [posts, readTrackingEnabled, setPosts]);

  return {
    siteErrors,
    slowSites: source.slowSites,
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
