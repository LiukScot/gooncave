import { useLocation, useNavigate } from '@tanstack/react-router';
import { useCallback, useEffect, useMemo, useState } from 'react';

import { readExploreQuery } from './exploreSnapshot';
import { explorePostKey } from './navSequence';
import { shiftAnchor, todayIso } from './popularPeriod';
import { useRememberSearch } from './recentSearches';
import { stackDuplicates } from './stackDuplicates';
import { useExploreDetailRoute } from './useExploreDetailRoute';
import { useExplorePostActions } from './useExplorePostActions';
import { useExploreResults } from './useExploreResults';
import { useExploreSequence } from './useExploreSequence';
import { useExploreSites } from './useExploreSites';
import { useOpenPostLink } from './useOpenPostLink';
import { useTagSubscriptionAction } from './useTagSubscriptionAction';

import {
  type ExploreFeed,
  type ExplorePost,
  type ExploreSort,
  type ExploreWindow
} from '@/api';
import { useChoose } from '@/components/confirm-dialog';
import { appendTagTerm, TAG_SEARCH_DELAY_MS } from '@/features/library/tagInputTokens';
import {
  queueRead,
  rememberReadPosts
} from '@/features/read-marks/readQueue';
import {
  readUnreadOnly,
  writeUnreadOnly
} from '@/features/read-marks/unreadOnly';
import { effectiveBlacklist } from '@/features/settings/blacklist';
import {
  EXPLORE_SCROLL_KEY,
  moveListAnchor,
  useWindowScrollScreen
} from '@/features/shell/windowScroll';
import { useDeviceProfile } from '@/hooks/device';
import { useDuplicateSettings } from '@/hooks/duplicates';
import {
  useBlacklistSettings,
  useExtraSettings
} from '@/hooks/settings';
import { useExploreUiStore } from '@/stores/exploreUiStore';

export { explorePostKey };
export type { ExploreSiteOption } from './useExploreSites';

export function useExploreController({
  feed
}: {
  /** The page of the menu on screen: a feed of its own, or Explore's search. */
  feed?: ExploreFeed;
} = {}) {
  const choose = useChoose();
  const blacklist = useBlacklistSettings();
  const capabilities = useDeviceProfile().data?.capabilities;
  const duplicatesAvailable = capabilities?.duplicates !== false;
  const duplicateSettings = useDuplicateSettings({ enabled: duplicatesAvailable });
  const {
    autoVoteOnFavorite,
    exploreStackDuplicates,
    readTrackingEnabled: configuredReadTracking,
    loaded: extraSettingsLoaded
  } = useExtraSettings();
  const readTrackingEnabled = extraSettingsLoaded && configuredReadTracking;

  /**
   * The search the reader left behind, resumed here rather than after the
   * first render: the snapshot's results are only used when they answer the
   * search on screen, so the search has to be right before anything asks.
   */
  const resumed = readExploreQuery();
  const [tagInput, setTagInput] = useState(resumed?.tagInput ?? '');
  const [tagQuery, setTagQuery] = useState(resumed?.tagQuery ?? '');
  // History has its own filters: an Explore search left in the box must not narrow it.
  const [historyTagInput, setHistoryTagInput] = useState('');
  const [historyTags, setHistoryTags] = useState('');
  const [historyPeriod, setHistoryPeriod] = useState<ExploreWindow>('all');
  const subscriptionsAvailable = capabilities?.subscriptions !== false;
  const navigate = useNavigate();
  const location = useLocation();
  const onExploreRoute = location.pathname === '/app/explore';
  const [browseSort, setSort] = useState<ExploreSort>(resumed?.sort ?? 'new');
  const sort: ExploreSort = feed ?? browseSort;
  const [popularWindow, setPopularWindow] = useState<ExploreWindow>(
    resumed?.popularWindow ?? 'day'
  );
  /** Any date inside the period shown; the backend widens it to the period. */
  const [popularDate, setPopularDate] = useState<string>(
    () => resumed?.popularDate ?? todayIso()
  );
  const [disabledSiteIds, setDisabledSiteIds] = useState<Set<string>>(
    () => new Set(resumed?.disabledSiteIds ?? [])
  );
  /**
   * Hide posts already shown. Kept in this component rather than the snapshot
   * because it is a lasting preference, not part of one search.
   */
  const [unreadOnly, setUnreadOnly] = useState(() => readUnreadOnly('explore'));
  // History is the read posts themselves: hiding them would leave nothing.
  const effectiveUnreadOnly =
    readTrackingEnabled && unreadOnly && sort !== 'history';
  const {
    actionFor: subscriptionActionFor,
    blacklistActionFor,
    runAction: runSubscriptionAction
  } = useTagSubscriptionAction();

  const [posts, setPosts] = useState<ExplorePost[]>([]);

  const [selectedPost, setSelectedPost] = useState<ExplorePost | null>(null);
  const poolContext = useExploreUiStore((state) => state.poolContext);
  const setPoolContext = useExploreUiStore((state) => state.setPoolContext);

  const {
    searchableSites,
    siteById,
    activeSiteIds,
    activeSiteKey,
    subscriptionKey,
    hasSubscriptions,
    subscribedTags,
    subscribedPools,
    subscriptionAliases,
    sitesLoaded,
    subscriptionsLoaded,
    subscriptionsLoading
  } = useExploreSites({ sort, tagQuery, disabledSiteIds });
  const sitesReady =
    sitesLoaded &&
    blacklist.loaded &&
    (!duplicatesAvailable || duplicateSettings.isFetched) &&
    (sort !== 'subscribed' || subscriptionsLoaded);

  /**
   * Blacklisted tags for the search on screen. Explore filters on the client
   * because the results already carry their tags, and because the boorus cap
   * how many terms one query may hold.
   */
  const hiddenTags = useMemo(
    () =>
      new Set(
        (sort === 'subscribed'
          ? blacklist.applyToSubscriptions
          : blacklist.applyToExplore)
          ? effectiveBlacklist(blacklist.tags, tagQuery)
          : []
      ),
    [blacklist.applyToExplore, blacklist.applyToSubscriptions, blacklist.tags, sort, tagQuery]
  );

  const favoriteEveryMatchedCopy =
    duplicateSettings.data?.enabled === true &&
    duplicateSettings.data.style === 'favorite_all';
  const {
    isFavorited,
    voteOf,
    pendingVoteKeys,
    pendingFavoriteKey,
    votePost,
    toggleFavorite,
    forgetAutomaticFavorites
  } = useExplorePostActions({
    posts,
    setPosts,
    setSelectedPost,
    siteById,
    favoriteEveryMatchedCopy,
    autoVoteOnFavorite
  });
  const query = {
    tagInput,
    tagQuery,
    sort: browseSort,
    popularWindow,
    popularDate,
    disabledSiteIds: [...disabledSiteIds]
  };
  const {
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
  } = useExploreResults({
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
  });

  useWindowScrollScreen(
    selectedPost
      ? { kind: 'detail', key: explorePostKey(selectedPost) }
      : poolContext
        ? null
        : { kind: 'list', key: EXPLORE_SCROLL_KEY }
  );

  const showLinkedPost = useCallback(
    (post: ExplorePost) => {
      // Opened like a result, so its own history entry is pushed and Back returns here.
      setPoolContext(null);
      useExploreUiStore.getState().setExcursionNav(null);
      setSelectedPost(post);
    },
    [setPoolContext]
  );
  const openPostLink = useOpenPostLink(showLinkedPost);
  /**
   * Searches for `value`, or opens the post when it is a link to one. The box goes back to the
   * current search, so the link never becomes a filter and closing the post returns to the
   * results as they were.
   */
  const applySearch = useCallback(
    (value: string) => {
      const link = openPostLink(value);
      if (link === 'search') setTagQuery(value.trim());
      else if (link === 'opened') setTagInput(tagQuery);
    },
    [openPostLink, tagQuery]
  );
  const rememberSearch = useRememberSearch();
  const submitSearch = useCallback(() => {
    rememberSearch(tagInput);
    applySearch(tagInput);
  }, [applySearch, rememberSearch, tagInput]);
  const searchNow = useCallback(
    (value: string) => {
      rememberSearch(value);
      setTagInput(value);
      applySearch(value);
    },
    [applySearch, rememberSearch]
  );

  // Remote search is costlier than the local gallery query, but it should
  // still behave like the same control. Abort handling in reload ensures a
  // slower older search cannot replace a newer one.
  useEffect(() => {
    const timer = window.setTimeout(() => {
      applySearch(tagInput);
    }, TAG_SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [applySearch, tagInput]);
  useEffect(() => {
    const timer = window.setTimeout(() => {
      setHistoryTags(historyTagInput.trim().toLowerCase());
    }, TAG_SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [historyTagInput]);

  /**
   * Runs the explore search off a tag pill. Same two actions as the gallery,
   * with the same meaning: Search adds the tag to what is already in the box
   * rather than replacing it (issue #307).
   */
  const selectTag = useCallback(
    async (tag: string, category: string) => {
      const mode = await choose('', {
        title: tag,
        copyTitle: true,
        actions: [
          { value: 'search', label: 'Search tag' },
          ...(subscriptionsAvailable ? [subscriptionActionFor(tag)] : []),
          blacklistActionFor(tag)
        ]
      });
      if (!mode) return;
      if (mode !== 'search') {
        await runSubscriptionAction(mode, tag, category);
        return;
      }
      const next = appendTagTerm(tagInput, tag);
      setTagInput(next);
      setTagQuery(next);
      setSort('new');
      setSelectedPost(null);
      // A search belongs to Explore, and the feeds have none.
      if (feed) void navigate({ to: '/app/explore', replace: true, search: {} });
    },
    [blacklistActionFor, choose, feed, navigate, runSubscriptionAction, subscriptionActionFor, subscriptionsAvailable, tagInput]
  );

  // Switching scale keeps the date the user is looking at, so going from a
  // day to its week shows the week that day belongs to.
  const stepPeriod = useCallback(
    (direction: -1 | 1) =>
      setPopularDate((current) =>
        shiftAnchor(popularWindow, current, direction)
      ),
    [popularWindow]
  );

  const enableAllSites = useCallback(() => setDisabledSiteIds(new Set()), []);

  const toggleSite = useCallback((siteId: string) => {
    setDisabledSiteIds((prev) => {
      const next = new Set(prev);
      if (next.has(siteId)) next.delete(siteId);
      else next.add(siteId);
      return next;
    });
  }, []);

  const updateReturnAnchor = useCallback(
    (post: ExplorePost) =>
      moveListAnchor(EXPLORE_SCROLL_KEY, explorePostKey(post)),
    []
  );

  const {
    navKeys,
    anchorKey,
    anchorIndex,
    stepTo,
    goRelative: sequenceGoRelative,
    neighbourAt,
    stacks
  } =
    useExploreSequence({
      posts,
      stack: exploreStackDuplicates ? stackDuplicates : undefined,
      poolContext,
      setPoolContext,
      selectedPost,
      setSelectedPost,
      onStep: updateReturnAnchor,
      hasMore,
      loading,
      loadMore,
      // Subscriptions are a backlog to read through: a page loads only when the reader asks.
      loadEarly: sort !== 'subscribed'
    });

  const toggleUnreadOnly = useCallback(() => {
    if (!readTrackingEnabled) return;
    setUnreadOnly((previous) => {
      writeUnreadOnly('explore', !previous);
      return !previous;
    });
  }, [readTrackingEnabled]);

  useEffect(() => {
    if (readTrackingEnabled) rememberReadPosts(posts);
  }, [posts, readTrackingEnabled]);
  useEffect(() => {
    if (readTrackingEnabled && selectedPost) rememberReadPosts([selectedPost]);
  }, [readTrackingEnabled, selectedPost]);

  // Looking at a post counts as reading it even while the filter is off. The
  // selection catches deep links, back, arrows and swipes, not only card clicks.
  const selectedPostKey = selectedPost ? explorePostKey(selectedPost) : null;
  useEffect(() => {
    if (!readTrackingEnabled || !selectedPostKey) return;
    queueRead('post', selectedPostKey);
  }, [readTrackingEnabled, selectedPostKey]);

  const {
    openPost,
    openExcursion,
    closeDetail,
    goRelative,
    hasPrev,
    hasNext,
    backLabel,
    excursionNav
  } = useExploreDetailRoute({
    feed,
    sort,
    tagQuery,
    onExploreRoute,
    posts,
    selectedPost,
    setSelectedPost,
    poolContext,
    setPoolContext,
    stepTo,
    sequenceGoRelative,
    anchorKey,
    anchorIndex,
    navKeyCount: navKeys.length,
    hasMore,
    rememberSearch
  });

  const pendingSearch = useExploreUiStore((state) => state.pendingSearch);
  const setPendingSearch = useExploreUiStore(
    (state) => state.setPendingSearch
  );

  // A search handed over from the gallery replaces the one on screen. The feeds
  // have no search box, so it shows in Explore. An empty one (Explore tapped
  // again in the menu) only clears the search.
  useEffect(() => {
    if (!onExploreRoute || pendingSearch === null) return;
    setPendingSearch(null);
    setTagInput(pendingSearch);
    setTagQuery(pendingSearch);
    if (pendingSearch && feed) {
      void navigate({ to: '/app/explore', replace: true, search: {} });
    }
  }, [feed, navigate, onExploreRoute, pendingSearch, setPendingSearch]);

  return {
    sitesLoading: !sitesReady,
    searchableSites,
    disabledSiteIds,
    toggleSite,
    enableAllSites,
    siteById,

    tagInput,
    setTagInput,
    searchNow,
    tagQuery,
    submitSearch,
    /** Runs the current search again, also when its text has not changed. */
    retrySearch: reload,
    /** Posts saved above the Subscriptions feed since it loaded. */
    newSubscriptionPosts,
    selectTag,
    readTrackingEnabled,
    unreadOnly: effectiveUnreadOnly,
    toggleUnreadOnly,
    readHidden,

    historyTagInput,
    setHistoryTagInput,
    /** Applies the History tag box now, without waiting for typing to settle. */
    searchHistoryNow: (value: string) => {
      setHistoryTagInput(value);
      setHistoryTags(value.trim().toLowerCase());
    },
    historyPeriod,
    setHistoryPeriod,
    removeFromHistory,

    sort,
    setSort,
    popularWindow,
    setPopularWindow,
    popularDate,
    stepPeriod,

    posts,
    siteErrors,
    slowSites,
    loading,
    hasMore,
    stacks,
    loadMore,
    markLoadedRead,

    selectedPost,
    // A neighbour not loaded yet (a pool page beyond what is in hand) is
    // null, and the swipe slides in a blank the way it does at the ends.
    prevPost: anchorIndex > 0 ? neighbourAt(anchorIndex - 1) : null,
    nextPost:
      anchorIndex >= 0 && anchorIndex < navKeys.length - 1
        ? neighbourAt(anchorIndex + 1)
        : null,
    prevPreview: excursionNav?.prevPreview ?? null,
    nextPreview: excursionNav?.nextPreview ?? null,
    openPost,
    openExcursion,
    backLabel,
    closeDetail,
    goRelative,
    hasPrev,
    hasNext,
    isFavorited,
    voteOf,
    pendingVoteKeys,
    pendingFavoriteKey,
    votePost,
    toggleFavorite,
    hasSubscriptions,
    subscribedTags,
    subscribedPools,
    subscriptionAliases,
    subscriptionsLoading: sort === 'subscribed' && subscriptionsLoading
  };
}

export type ExploreController = ReturnType<typeof useExploreController>;
