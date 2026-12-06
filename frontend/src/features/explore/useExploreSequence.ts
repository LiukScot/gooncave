import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';

import { anchorIndexOf, explorePostKey, firstLoadedHead, relativeStep, sequenceKeys } from './navSequence';

import { api, type ExplorePost } from '@/api';
import type { useExploreUiStore } from '@/stores/exploreUiStore';

type PoolContext = ReturnType<typeof useExploreUiStore.getState>['poolContext'];

export type ExploreSequence = {
  /** Every post of the sequence, in order, as `siteId:remoteId`. */
  navKeys: string[];
  /** The post the reader's place is on, which may be outside the sequence. */
  anchorKey: string | null;
  /** Where the reader stands in it; -1 when they stand outside it. */
  anchorIndex: number;
  /** Moves along the sequence: the open post and the place travel together. */
  stepTo: (post: ExplorePost) => void;
  /** Prev/Next, the arrows and a swipe. */
  goRelative: (delta: number) => void;
  /**
   * The posts before and after the reader's place, when they are loaded ones. A neighbour not
   * loaded yet (a pool page beyond what is in hand) is null, and the swipe slides in a blank the
   * way it does at the ends.
   */
  prevPost: ExplorePost | null;
  nextPost: ExplorePost | null;
  /** The loaded posts as the grid shows them: copies of one image together, first one first. */
  stacks: ExplorePost[][];
  /** Next was asked for past the last loaded post, and the next page is still on its way. */
  waitingNext: boolean;
};

const singles = (posts: ExplorePost[]): ExplorePost[][] =>
  posts.map((post) => [post]);

/**
 * What Prev/Next, the arrows and a swipe move through: a pool the reader
 * opened as a gallery, first page to last, and otherwise the results on
 * screen. Opening a pool's page from the navigator above a post does not
 * start a pool here — that block is a way out of the post, not a sequence
 * the reader chose to read.
 *
 * `stack` groups copies of one image the way the grid does. The results
 * sequence steps from group to group, so a copy the grid hides is never a
 * step of its own.
 */
export const useExploreSequence = ({
  posts,
  stack = singles,
  poolContext,
  setPoolContext,
  selectedPost,
  setSelectedPost,
  onStep,
  hasMore,
  loading,
  loadMore,
  loadEarly = true
}: {
  posts: ExplorePost[];
  stack?: (posts: ExplorePost[]) => ExplorePost[][];
  poolContext: PoolContext;
  setPoolContext: (context: PoolContext) => void;
  selectedPost: ExplorePost | null;
  setSelectedPost: (post: ExplorePost) => void;
  onStep?: (post: ExplorePost) => void;
  hasMore: boolean;
  loading: boolean;
  loadMore: () => Promise<ExplorePost[]>;
  /** Load the next page while the reader is near the end; stepping past the end loads it anyway. */
  loadEarly?: boolean;
}): ExploreSequence => {
  const stacks = useMemo(() => stack(posts), [stack, posts]);
  const { navKeys, groupKeyOf } = useMemo(
    () => sequenceKeys(poolContext, stacks),
    [poolContext, stacks]
  );
  const knownPosts = poolContext ? poolContext.posts : posts;
  const openKey = selectedPost ? explorePostKey(selectedPost) : null;
  const selectedKey = openKey ? groupKeyOf.get(openKey) ?? openKey : null;
  /**
   * The last post reached through the sequence itself. A post opened as an
   * excursion — a pool navigator's Prev/Next, a related post — is not in the
   * sequence, and leaves this where it was, so the next arrow carries on
   * beside the post the reader had actually opened.
   */
  const [anchorKey, setAnchorKey] = useState<string | null>(null);
  const anchorIndex = anchorIndexOf(
    navKeys,
    selectedKey,
    anchorKey ? groupKeyOf.get(anchorKey) ?? anchorKey : null
  );
  const navigationGenerationRef = useRef(0);
  const [waitingNext, setWaitingNext] = useState(false);
  /** The wait is for a load already running when Next was asked for, so loadMore had nothing to give. */
  const waitsForRunningLoadRef = useRef(false);
  useLayoutEffect(() => {
    navigationGenerationRef.current += 1;
    setWaitingNext(false);
  }, [openKey, poolContext?.siteId, poolContext?.poolId]);
  /**
   * The post the reader reached with Next or Prev, rather than opened from the grid. Only a reader
   * stepping along is heading for the end: opening one of the last posts from the grid would
   * otherwise load the next page as if Load more had been pressed.
   */
  const [steppedKey, setSteppedKey] = useState<string | null>(null);
  useEffect(() => {
    if (!selectedPost) setSteppedKey(null);
  }, [selectedPost]);
  const prefetchedRef = useNextResultsPrefetch({
    active: Boolean(selectedPost),
    wanted: loadEarly && openKey !== null && steppedKey === openKey && !poolContext && hasMore && !loading,
    anchorIndex,
    navKeys,
    openKey,
    loadMore
  });
  const poolPrefetchedRef = usePoolPagePrefetch({
    poolContext: selectedPost ? poolContext : null,
    nextKey: anchorIndex < 0 ? undefined : navKeys[anchorIndex + 1],
    knownPosts
  });

  /**
   * Moves the reader: the open post and their place in the sequence travel
   * together. Only the ways of moving *along* the sequence call this — a
   * tile, an arrow, a swipe, a page picked out of the pool gallery. An
   * excursion opens a post with setSelectedPost alone, which is what keeps
   * the place still while the reader looks around.
   */
  const stepTo = useCallback(
    (post: ExplorePost) => {
      navigationGenerationRef.current += 1;
      setSelectedPost(post);
      setAnchorKey(explorePostKey(post));
      onStep?.(post);
    },
    [onStep, setSelectedPost]
  );
  const stepAlong = useCallback(
    (post: ExplorePost) => {
      setSteppedKey(explorePostKey(post));
      stepTo(post);
    },
    [stepTo]
  );

  const nextFailed = useCallback(() => {
    setWaitingNext(false);
    if (hasMore) {
      toast.error('The next posts did not load', {
        description: 'Check your connection, then try again.',
        action: { label: 'Try again', onClick: () => goRelativeRef.current(1) }
      });
    } else {
      toast.message('No more posts');
    }
  }, [hasMore]);
  const goRelativeRef = useRef<(delta: number) => void>(() => {});

  const goRelative = useCallback(
    (delta: number) => {
      const generation = ++navigationGenerationRef.current;
      if (anchorIndex < 0) return;
      const step = relativeStep(
        anchorIndex,
        delta,
        navKeys.length,
        !poolContext && hasMore
      );
      if (step === null) return;
      if (step === 'load-next') {
        setWaitingNext(true);
        // A load the grid started makes loadMore return nothing: the step waits for its posts.
        waitsForRunningLoadRef.current = loading;
        if (loading) return;
        const edgeKey = navKeys.at(-1);
        const pending =
          edgeKey &&
          prefetchedRef.current?.edgeKey === edgeKey &&
          prefetchedRef.current.loaded?.length !== 0
            ? prefetchedRef.current.promise
            : loadMore();
        void pending.then((loaded) => {
          if (generation !== navigationGenerationRef.current) return;
          const next = firstLoadedHead(stack([...posts, ...loaded]), loaded);
          if (next) stepAlong(next);
          else nextFailed();
        });
        return;
      }
      const targetKey = navKeys[step];
      const known = knownPosts.find(
        (post) => explorePostKey(post) === targetKey
      );
      if (known) {
        stepAlong(known);
        return;
      }
      if (!poolContext) return;
      // A pool page nobody has loaded yet: read it on the way there.
      const { siteId, poolId, postIds } = poolContext;
      const pending = poolPrefetchedRef.current?.key === targetKey
        ? poolPrefetchedRef.current.promise
        : api.explorePost(siteId, targetKey.slice(siteId.length + 1));
      pending
        .then(({ post }) => {
          if (generation !== navigationGenerationRef.current) return;
          setPoolContext({
            siteId,
            poolId,
            postIds,
            posts: [...knownPosts, post]
          });
          stepAlong(post);
        })
        .catch((err: Error) => {
          if (generation !== navigationGenerationRef.current) return;
          toast.error(`Could not open the next page: ${err.message}`);
        });
    },
    [
      anchorIndex,
      hasMore,
      knownPosts,
      loading,
      loadMore,
      navKeys,
      nextFailed,
      poolContext,
      poolPrefetchedRef,
      posts,
      prefetchedRef,
      setPoolContext,
      stack,
      stepAlong
    ]
  );

  useLayoutEffect(() => {
    goRelativeRef.current = goRelative;
  }, [goRelative]);
  const nextLoaded = anchorIndex >= 0 && anchorIndex < navKeys.length - 1;
  useEffect(() => {
    if (!waitingNext || !waitsForRunningLoadRef.current) return;
    // A new search replaced the list: there is no "next" of the open post to report on.
    if (anchorIndex < 0) {
      setWaitingNext(false);
      return;
    }
    if (nextLoaded) {
      const next = knownPosts.find((post) => explorePostKey(post) === navKeys[anchorIndex + 1]);
      if (next) stepAlong(next);
      else nextFailed();
      return;
    }
    if (!loading) nextFailed();
  }, [anchorIndex, knownPosts, loading, navKeys, nextFailed, nextLoaded, stepAlong, waitingNext]);

  const neighbourAt = (index: number): ExplorePost | null =>
    knownPosts.find((post) => explorePostKey(post) === navKeys[index]) ?? null;

  const placed = anchorIndex >= 0;
  return {
    navKeys,
    anchorKey,
    anchorIndex,
    stepTo,
    goRelative,
    prevPost: placed ? neighbourAt(anchorIndex - 1) : null,
    nextPost: placed ? neighbourAt(anchorIndex + 1) : null,
    stacks,
    waitingNext
  };
};

type ResultsPrefetch = { edgeKey: string; promise: Promise<ExplorePost[]>; loaded?: ExplorePost[] };

/**
 * Loads the next page of results while the reader is two posts from the end, once per open post,
 * so a step past the end finds it already on its way.
 */
function useNextResultsPrefetch({
  active,
  wanted,
  anchorIndex,
  navKeys,
  openKey,
  loadMore
}: {
  /** A post is open; closing it forgets the page in flight. */
  active: boolean;
  wanted: boolean;
  anchorIndex: number;
  navKeys: string[];
  openKey: string | null;
  loadMore: () => Promise<ExplorePost[]>;
}) {
  const prefetchedRef = useRef<ResultsPrefetch | null>(null);
  const prefetchedForAnchorRef = useRef<string | null>(null);
  useEffect(() => {
    if (!active) {
      prefetchedRef.current = null;
      prefetchedForAnchorRef.current = null;
      return;
    }
    if (!wanted || anchorIndex < 0 || anchorIndex < navKeys.length - 2) return;
    const edgeKey = navKeys.at(-1);
    if (!edgeKey || prefetchedForAnchorRef.current === openKey) return;
    prefetchedForAnchorRef.current = openKey;
    const prefetch: ResultsPrefetch = { edgeKey, promise: loadMore() };
    prefetchedRef.current = prefetch;
    void prefetch.promise.then(
      (loaded) => { prefetch.loaded = loaded; },
      () => { prefetch.loaded = []; }
    );
  }, [active, wanted, anchorIndex, navKeys, openKey, loadMore]);
  return prefetchedRef;
}

/** Reads the pool's next page ahead when nobody has loaded it, so the step to it is instant. */
function usePoolPagePrefetch({
  poolContext,
  nextKey,
  knownPosts
}: {
  poolContext: PoolContext;
  nextKey: string | undefined;
  knownPosts: ExplorePost[];
}) {
  const poolPrefetchedRef = useRef<{
    key: string;
    promise: ReturnType<typeof api.explorePost>;
  } | null>(null);
  useEffect(() => {
    if (!poolContext || !nextKey) return;
    if (knownPosts.some((post) => explorePostKey(post) === nextKey)) return;
    const controller = new AbortController();
    const promise = api.explorePost(
      poolContext.siteId,
      nextKey.slice(poolContext.siteId.length + 1),
      controller.signal
    );
    const prefetch = { key: nextKey, promise };
    poolPrefetchedRef.current = prefetch;
    void promise.catch((err: Error) => {
      if (poolPrefetchedRef.current === prefetch) poolPrefetchedRef.current = null;
      if (!controller.signal.aborted) {
        console.warn(`[pools] next page preload failed: ${err.message}`);
      }
    });
    return () => {
      controller.abort();
      if (poolPrefetchedRef.current === prefetch) poolPrefetchedRef.current = null;
    };
  }, [knownPosts, nextKey, poolContext]);
  return poolPrefetchedRef;
}
