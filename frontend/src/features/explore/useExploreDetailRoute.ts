import { useLocation, useNavigate, useRouter } from '@tanstack/react-router';
import { useCallback, useEffect, useRef } from 'react';

import { detailBack } from './detailBack';
import { explorePostKey } from './navSequence';

import { LIBRARY_SITE_ID, type ExploreFeed, type ExplorePost, type ExploreSort } from '@/api';
import { getDetailUrlSyncAction } from '@/features/shell/galleryDetailSync';
import { EXPLORE_SCROLL_KEY, rememberListPlace } from '@/features/shell/windowScroll';
import { useEdgeSwipeBack } from '@/lib/edgeSwipeBack';
import { isOnline } from '@/lib/online';
import { transitionView } from '@/lib/viewTransitions';
import { useExploreUiStore } from '@/stores/exploreUiStore';

type PoolContext = ReturnType<typeof useExploreUiStore.getState>['poolContext'];

/** The detail view's way back: to the pool it was opened from, or to the page it was opened on. */
export function exploreBackLabel(sort: ExploreSort, inPool: boolean): string {
  if (inPool) return 'Back to pool';
  if (sort === 'subscribed') return 'Back to subscriptions';
  if (sort === 'history') return 'Back to history';
  return 'Back to explore';
}

/**
 * The open post: opening and closing it, its place in the URL and in history, the edge swipe
 * back, posts handed over from other pages, and the Back and Prev/Next controls of the header.
 */
export function useExploreDetailRoute({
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
  navKeyCount,
  hasMore,
  rememberSearch
}: {
  feed?: ExploreFeed;
  sort: ExploreSort;
  tagQuery: string;
  onExploreRoute: boolean;
  posts: ExplorePost[];
  selectedPost: ExplorePost | null;
  setSelectedPost: (post: ExplorePost | null) => void;
  poolContext: PoolContext;
  setPoolContext: (context: PoolContext) => void;
  stepTo: (post: ExplorePost) => void;
  sequenceGoRelative: (delta: number) => void;
  anchorKey: string | null;
  anchorIndex: number;
  navKeyCount: number;
  hasMore: boolean;
  rememberSearch: (query: string) => void;
}) {
  const navigate = useNavigate();
  const openPost = useCallback(
    (post: ExplorePost) => {
      rememberListPlace(EXPLORE_SCROLL_KEY, explorePostKey(post));
      // A Gallery file opens in the Gallery, and so does a post whose site is out of reach.
      if (post.libraryFileId && (post.siteId === LIBRARY_SITE_ID || !isOnline())) {
        useExploreUiStore.setState({ fileOpensFromHistory: true });
        void navigate({ to: '/app/gallery', search: { fileId: post.libraryFileId, fs: undefined } });
        return;
      }
      // A search whose results got opened is one worth offering again.
      if (sort !== 'subscribed' && sort !== 'history') rememberSearch(tagQuery);
      // Opened from the results: whatever pool was being read is over.
      setPoolContext(null);
      useExploreUiStore.getState().setExcursionNav(null);
      stepTo(post);
    },
    [navigate, rememberSearch, setPoolContext, sort, stepTo, tagQuery]
  );

  // The open post is mirrored into `?post=`, so the browser's back button
  // returns to the results instead of leaving explore. Same single-action
  // rule as the gallery, so a change can never bounce between the two sides.
  const router = useRouter();
  const pendingPost = useExploreUiStore((state) => state.pendingPost);
  const setPendingPost = useExploreUiStore((state) => state.setPendingPost);
  const excursionNav = useExploreUiStore((state) => state.excursionNav);
  const setExcursionNav = useExploreUiStore(
    (state) => state.setExcursionNav
  );
  const urlPostKey = (useLocation().search as { post?: string }).post;

  const previousUrlPostKeyRef = useRef<string | undefined>(undefined);
  // Tracks whether we pushed the entry, so closing pops it rather than
  // stacking a replace: otherwise every open/close cycle adds history.
  const detailEntryPushedRef = useRef(false);

  useEffect(() => {
    if (!urlPostKey) detailEntryPushedRef.current = false;
  }, [urlPostKey]);

  const closeRequestedRef = useRef(false);

  const closeDetail = useCallback((animated = true) => {
    const changeView = (update: () => void) => {
      if (animated) transitionView('detail-close', update);
      else update();
    };
    const back = detailBack({
      inPool: Boolean(poolContext),
      excursion: excursionNav,
      entryPushed: detailEntryPushedRef.current
    });
    switch (back.to) {
      case 'pool': {
        if (!poolContext) return;
        // Reading a pool: back belongs to the pool the reader came from, not to
        // an explore search they may never have run.
        const { siteId, poolId } = poolContext;
        setPoolContext(null);
        setSelectedPost(null);
        void navigate({
          to: '/app/pool',
          search: { site: siteId, pool: poolId }
        });
        return;
      }
      case 'excursion':
        changeView(() => {
          setSelectedPost(null);
          setExcursionNav(null);
          excursionNav?.close();
        });
        return;
      case 'pushed':
        detailEntryPushedRef.current = false;
        // The post only leaves the screen once the URL has dropped it, in the
        // sync effect below; this tells that pass the close was asked for
        // here, so it animates. A browser back does not: iOS already animates
        // its own.
        closeRequestedRef.current = animated;
        router.history.back();
        return;
      case 'grid':
        changeView(() => setSelectedPost(null));
    }
  }, [
    setSelectedPost,
    excursionNav,
    navigate,
    poolContext,
    router,
    setExcursionNav,
    setPoolContext
  ]);

  // A short swipe goes forward to a post the results may not hold.
  const swipedPostRef = useRef<ExplorePost | null>(null);

  useEdgeSwipeBack(
    () => {
      if (!onExploreRoute || !selectedPost) return false;
      // The panel owns this state, and fullscreen is left with its own button.
      if (document.querySelector('.file-detail-media-wrap.is-fullscreen')) return false;
      const post = selectedPost;
      swipedPostRef.current = post;
      const leave = () => closeDetail(false);
      const back = detailBack({
        inPool: Boolean(poolContext),
        excursion: excursionNav,
        entryPushed: detailEntryPushedRef.current
      });
      switch (back.to) {
        case 'pushed':
          return true;
        case 'grid':
          return { leave, stay: () => setSelectedPost(post) };
        case 'excursion':
          if (back.byHistory) return true;
          break;
        case 'pool':
          break;
      }
      return {
        leave,
        stay: () => {
          setPoolContext(poolContext);
          setExcursionNav(excursionNav);
          setPendingPost({
            post,
            anchors: false,
            place: poolContext?.posts.find((each) => explorePostKey(each) === anchorKey)
          });
          // Leaving for a pool pushed an entry, and the excursions replaced theirs.
          if (poolContext) {
            router.history.back();
            return;
          }
          void navigate({
            to: '/app/explore',
            replace: true,
            search: { post: explorePostKey(post), feed }
          });
        }
      };
    },
    () => {
      detailEntryPushedRef.current = true;
    }
  );

  useEffect(() => {
    if (!onExploreRoute) return;
    if (
      pendingPost &&
      explorePostKey(pendingPost.post) === urlPostKey
    ) {
      return;
    }
    const action = getDetailUrlSyncAction({
      urlFileId: urlPostKey,
      previousUrlFileId: previousUrlPostKeyRef.current,
      selectedFileId: selectedPost ? explorePostKey(selectedPost) : undefined
    });

    if (action.type === 'open') {
      const match = posts.find(
        (post) => explorePostKey(post) === action.fileId
      );
      // The results may not hold this post yet (a reload lands here before
      // the first page arrives); leave the ref so the next update retries.
      if (!match) {
        const swiped = swipedPostRef.current;
        if (!swiped || explorePostKey(swiped) !== action.fileId) return;
        setSelectedPost(swiped);
      } else {
        stepTo(match);
      }
    } else if (action.type === 'close') {
      detailEntryPushedRef.current = false;
      if (closeRequestedRef.current) {
        closeRequestedRef.current = false;
        transitionView('detail-close', () => setSelectedPost(null));
      } else {
        setSelectedPost(null);
      }
    } else if (action.type === 'mirror-url') {
      if (action.mode === 'push') detailEntryPushedRef.current = true;
      void navigate({
        to: '/app/explore',
        replace: action.mode === 'replace',
        search: (previous) => ({ ...previous, post: action.fileId })
      });
    } else if (action.type === 'clear-url') {
      detailEntryPushedRef.current = false;
      void navigate({
        to: '/app/explore',
        replace: true,
        search: (previous) => ({ ...previous, post: undefined })
      });
    }

    previousUrlPostKeyRef.current = urlPostKey;
  }, [
    setSelectedPost,
    navigate,
    onExploreRoute,
    pendingPost,
    posts,
    selectedPost,
    stepTo,
    urlPostKey
  ]);

  // A post handed over from somewhere else opens on arrival. It travels as an
  // object because the current results may not contain it; its identity is
  // already in the URL so Back has the right history entry from the start.
  useEffect(() => {
    if (!onExploreRoute || !pendingPost) return;
    setPendingPost(null);
    // An excursion shows the post without taking the reader's place with it.
    if (pendingPost.anchors) {
      stepTo(pendingPost.post);
      return;
    }
    if (pendingPost.place) stepTo(pendingPost.place);
    setSelectedPost(pendingPost.post);
  }, [onExploreRoute, pendingPost, setPendingPost, setSelectedPost, stepTo]);

  const openExcursion = useCallback(
    (post: ExplorePost) => setSelectedPost(post),
    [setSelectedPost]
  );
  const goRelative = excursionNav?.goRelative ?? sequenceGoRelative;
  const hasPrev = excursionNav?.hasPrev ?? anchorIndex > 0;
  const hasNext =
    excursionNav?.hasNext ??
    (anchorIndex >= 0 && (anchorIndex < navKeyCount - 1 || hasMore));
  const backLabel = excursionNav?.backLabel ?? exploreBackLabel(sort, Boolean(poolContext));

  // The header owns Back and Prev/Next for the gallery; explore publishes the
  // same controls here so both pages get them from one place.
  const setDetailNav = useExploreUiStore((state) => state.setDetailNav);
  useEffect(() => {
    if (!selectedPost) {
      setDetailNav(null);
      return;
    }
    setDetailNav({
      backLabel,
      hasPrev,
      hasNext,
      goRelative,
      close: closeDetail
    });
  }, [
    selectedPost,
    backLabel,
    hasNext,
    hasPrev,
    goRelative,
    closeDetail,
    setDetailNav
  ]);

  // Leaving the page must not strand the header showing a post's controls.
  useEffect(
    () => () => {
      setDetailNav(null);
    },
    [setDetailNav]
  );

  return {
    openPost,
    openExcursion,
    closeDetail,
    goRelative,
    hasPrev,
    hasNext,
    backLabel,
    excursionNav
  };
}
