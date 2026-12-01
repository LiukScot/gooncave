import { useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';
import { toast } from 'sonner';

import { notifyActionError } from './actionToast';
import {
  automaticDuplicateFavoriteTargets,
  copiesToUnfavorite,
  drainAutomaticFavoriteQueue,
  galleryMatchBatches,
  type AutomaticFavoriteQueueItem
} from './automaticDuplicateFavorites';
import { shouldAutoVote } from './autoVote';
import { sendWhenSiteAllows } from './favoriteRetryQueue';
import { explorePostKey } from './navSequence';
import { voteDelta } from './voteDelta';

import { api, type ExplorePost, type RelatedPost } from '@/api';
import { queryKeys } from '@/lib/query-keys';

const FAVORITE_SETTLE_MS = 150;

/** Votes and favorites on Explore posts, including favoriting every copy that matches a Gallery file. */
export function useExplorePostActions({
  posts,
  setPosts,
  setSelectedPost,
  siteById,
  favoriteEveryMatchedCopy,
  autoVoteOnFavorite
}: {
  posts: ExplorePost[];
  setPosts: Dispatch<SetStateAction<ExplorePost[]>>;
  setSelectedPost: Dispatch<SetStateAction<ExplorePost | null>>;
  siteById: ReadonlyMap<string, { canVote: boolean; canFavorite: boolean }>;
  favoriteEveryMatchedCopy: boolean;
  autoVoteOnFavorite: boolean;
}) {
  /**
   * Favorites added or removed in this session, keyed by post. The server
   * marks what it already knew about, so this only has to cover the gap
   * between a click and the next fetch — which is why it is never cleared
   * when results reload, and why it has to be able to say `false`: a post
   * the server still believes is favorited has just been un-favorited here.
   */
  const [favoriteOverrides, setFavoriteOverrides] = useState<
    Map<string, boolean>
  >(() => new Map());

  const isFavorited = useCallback(
    (post: ExplorePost) =>
      favoriteOverrides.get(explorePostKey(post)) ?? post.favorited,
    [favoriteOverrides]
  );

  const queryClient = useQueryClient();
  /**
   * The overrides end with this view, while the results, their snapshot and the
   * related strips (kept an hour) hand the same post objects back when the reader
   * returns: the choice has to be written into them too.
   */
  const recordFavorite = useCallback(
    (key: string, favorited: boolean) => {
      const patch = <Post extends ExplorePost>(entry: Post): Post =>
        explorePostKey(entry) === key ? { ...entry, favorited } : entry;
      setPosts((current) => current.map((entry) =>
        explorePostKey(entry) === key ? { ...entry, favorited, favoriteDeclined: !favorited } : entry
      ));
      queryClient.setQueriesData<RelatedPost[]>(
        {
          predicate: ({ queryKey }) =>
            (queryKey[0] === 'explore' && queryKey[1] === 'post-relations') ||
            (queryKey[0] === queryKeys.files.all[0] && queryKey.at(-1) === 'relations')
        },
        (related) => related?.map(patch)
      );
    },
    [queryClient, setPosts]
  );

  const [votedKeys, setVotedKeys] = useState<Map<string, 1 | -1 | null>>(
    () => new Map()
  );

  /**
   * The vote to paint on the buttons: this session's click if there was one,
   * otherwise whatever the booru says the account already cast. A booru that
   * reports nothing leaves the buttons uncoloured rather than claiming the
   * post was never voted on.
   */
  const voteOf = useCallback(
    (post: ExplorePost): 1 | -1 | null => {
      const local = votedKeys.get(explorePostKey(post));
      if (local !== undefined) return local;
      return post.voted === 1 || post.voted === -1 ? post.voted : null;
    },
    [votedKeys]
  );

  // Two keys, not one: favoriting downloads the file and takes seconds, and
  // a single flag made it disable the vote buttons for that whole time.
  const [pendingVoteKeys, setPendingVoteKeys] = useState<ReadonlySet<string>>(new Set());
  const [pendingFavoriteKey, setPendingFavoriteKey] = useState<string | null>(
    null
  );
  const favoriteDesiredRef = useRef(new Map<string, boolean>());
  const favoriteWorkersRef = useRef(new Map<string, Promise<void>>());
  const favoritesWaitingRef = useRef(0);
  const automaticFavoriteAttemptsRef = useRef(new Set<string>());
  const galleryMatchAttemptsRef = useRef(new Set<string>());
  const [galleryMatchRevision, setGalleryMatchRevision] = useState(0);
  const automaticFavoriteQueueRef = useRef<AutomaticFavoriteQueueItem[]>([]);
  const automaticFavoriteWorkerRef = useRef<Promise<void> | null>(null);
  const automaticFavoriteGenerationRef = useRef(0);
  const deferredFavoriteVoteRef = useRef(new Map<string, 1 | -1 | null>());

  useEffect(
    () => () => {
      automaticFavoriteGenerationRef.current += 1;
      automaticFavoriteQueueRef.current.length = 0;
    },
    []
  );

  /** Stops the automatic favorites of the results being replaced, and lets the new ones be tried. */
  const forgetAutomaticFavorites = useCallback(() => {
    automaticFavoriteGenerationRef.current += 1;
    automaticFavoriteAttemptsRef.current.clear();
    galleryMatchAttemptsRef.current.clear();
    automaticFavoriteQueueRef.current.length = 0;
  }, []);

  useEffect(() => {
    if (!favoriteEveryMatchedCopy) {
      galleryMatchAttemptsRef.current.clear();
      return;
    }
    const candidates = posts.filter((post) => {
      const key = explorePostKey(post);
      return Boolean(
        post.matchPreviewUrl &&
        !post.galleryFavoriteMatch &&
        !post.favoriteDeclined &&
        !isFavorited(post) &&
        siteById.get(post.siteId)?.canFavorite &&
        !galleryMatchAttemptsRef.current.has(key)
      );
    });
    if (!candidates.length) return;

    for (const post of candidates) {
      galleryMatchAttemptsRef.current.add(explorePostKey(post));
    }
    const generation = automaticFavoriteGenerationRef.current;
    void (async () => {
      for (const batch of galleryMatchBatches(candidates)) {
        if (generation !== automaticFavoriteGenerationRef.current) return;
        const { keys } = await api.exploreGalleryMatches(batch);
        if (generation !== automaticFavoriteGenerationRef.current) return;
        const matched = new Set(keys);
        if (matched.size) {
          setPosts((current) => current.map((post) =>
            matched.has(explorePostKey(post))
              ? { ...post, galleryFavoriteMatch: true }
              : post
          ));
        }
      }
    })().catch((error) => {
      if (generation !== automaticFavoriteGenerationRef.current) return;
      notifyActionError('Could not check your gallery for matches', error);
    });
  }, [
    favoriteEveryMatchedCopy,
    galleryMatchRevision,
    isFavorited,
    posts,
    setPosts,
    siteById
  ]);

  const addToScore = useCallback((key: string, delta: number) => {
    if (delta === 0) return;
    const patch = (post: ExplorePost): ExplorePost =>
      explorePostKey(post) !== key || post.score === null
        ? post
        : { ...post, score: post.score + delta };
    setPosts((current) => current.map(patch));
    setSelectedPost((current) => current && patch(current));
  }, [setPosts, setSelectedPost]);

  const votePost = useCallback(
    async (post: ExplorePost, score: 1 | -1) => {
      const key = explorePostKey(post);
      const previousVote = voteOf(post);
      const nextVote = previousVote === score ? null : score;
      const delta = voteDelta(previousVote, nextVote ?? 0);
      setVotedKeys((current) => new Map(current).set(key, nextVote));
      addToScore(key, delta);
      if (favoriteWorkersRef.current.has(key)) {
        deferredFavoriteVoteRef.current.set(key, nextVote);
        return true;
      }
      setPendingVoteKeys((current) => new Set(current).add(key));
      try {
        await api.exploreVote({
          siteId: post.siteId,
          remoteId: post.remoteId,
          score: nextVote ?? 0,
          previousScore: nextVote === null ? previousVote ?? undefined : undefined
        });
        return true;
      } catch (err) {
        setVotedKeys((current) => new Map(current).set(key, previousVote));
        addToScore(key, -delta);
        notifyActionError(`Could not save your vote on ${post.siteName}`, err);
        return false;
      } finally {
        setPendingVoteKeys((current) => {
          const next = new Set(current);
          next.delete(key);
          return next;
        });
      }
    },
    [addToScore, voteOf]
  );

  /**
   * Adds or drops the favorite, whichever the post is not already.
   *
   * The heart flips before the request answers: favoriting downloads the
   * file on the server and takes seconds, and a button that does nothing
   * visible for that long reads as broken. A failure puts it back and says
   * why.
   */
  const toggleFavorite = useCallback(
    async (
      post: ExplorePost,
      favorited: boolean,
      refreshGalleryMatches = true,
      withCopies = true
    ) => {
      const key = explorePostKey(post);
      const desired = !favorited;
      // Copies of one picture on other sites were favorited together, so they
      // leave together: one left behind keeps the file in the library and,
      // as the stack still has a favorite, is the reason to favorite this one again.
      if (!desired && withCopies && favoriteEveryMatchedCopy) {
        for (const copy of copiesToUnfavorite(posts, post, isFavorited)) {
          void toggleFavorite(copy, true, false, false);
        }
      }
      // A post's own saved copy keeps it marked as a matched copy until the
      // matches refresh, so favoriting every matched copy must leave alone a
      // post the person has already chosen for.
      automaticFavoriteAttemptsRef.current.add(key);
      favoriteDesiredRef.current.set(key, desired);
      setFavoriteOverrides((current) => new Map(current).set(key, desired));
      // Saved with the posts, so a list restored on return does not favorite it again.
      recordFavorite(key, desired);

      // Every click updates the desired state above. One worker serializes the
      // slow writes and re-checks that state after each response, collapsing
      // any number of rapid clicks into at most the calls needed to reach the
      // final choice.
      const running = favoriteWorkersRef.current.get(key);
      if (running) {
        await running;
        return favoriteDesiredRef.current.get(key) === desired;
      }

      const previousVote = voteOf(post);
      const optimisticAutoVote = desired && shouldAutoVote(
        autoVoteOnFavorite,
        siteById.get(post.siteId)?.canVote ?? false,
        previousVote
      );
      const optimisticVoteDelta = optimisticAutoVote
        ? voteDelta(previousVote, 1)
        : 0;
      let autoVoteRolledBack = false;
      const rollbackAutoVote = () => {
        if (!optimisticAutoVote || autoVoteRolledBack) return;
        autoVoteRolledBack = true;
        setVotedKeys((current) => {
          const next = new Map(current);
          if (previousVote === null) next.delete(key);
          else next.set(key, previousVote);
          return next;
        });
        addToScore(key, -optimisticVoteDelta);
      };
      setPendingFavoriteKey(key);
      if (optimisticAutoVote) {
        setVotedKeys((current) => new Map(current).set(key, 1));
        addToScore(key, optimisticVoteDelta);
      }
      const worker = (async () => {
        let actual = favorited;
        let favoriteWasSent = false;
        let remoteVote = previousVote;
        try {
          while (true) {
            if (actual !== favoriteDesiredRef.current.get(key)) {
              await new Promise((resolve) =>
                globalThis.setTimeout(resolve, FAVORITE_SETTLE_MS)
              );
              if (actual === favoriteDesiredRef.current.get(key)) continue;
              const target = favoriteDesiredRef.current.get(key)!;
              if (target) {
                favoriteWasSent = true;
                let waited = false;
                const favoriteResult = await sendWhenSiteAllows(
                  post.siteId,
                  () =>
                    api.exploreFavorite({
                      siteId: post.siteId,
                      remoteId: post.remoteId,
                      fileUrl: post.fileUrl ?? undefined,
                      autoVote: optimisticAutoVote
                    }),
                  () => favoriteDesiredRef.current.get(key) === true,
                  () => {
                    if (!waited) favoritesWaitingRef.current += 1;
                    waited = true;
                    toast.info(`${post.siteName} is not taking favorites right now`, {
                      id: 'favorites-waiting',
                      description: 'Retrying automatically…'
                    });
                  }
                ).finally(() => {
                  // The notice stays while another favorite is still waiting.
                  if (waited && (favoritesWaitingRef.current -= 1) === 0) {
                    toast.dismiss('favorites-waiting');
                  }
                });
                // Un-favorited while it waited in the queue: nothing was added.
                if (!favoriteResult) {
                  rollbackAutoVote();
                  continue;
                }
                actual = true;
                if (optimisticAutoVote) {
                  remoteVote = favoriteResult.voteError ? previousVote : 1;
                  if (
                    favoriteResult.voteError &&
                    !deferredFavoriteVoteRef.current.has(key)
                  ) {
                    rollbackAutoVote();
                    notifyActionError(`Could not save your vote on ${post.siteName}`, favoriteResult.voteError);
                  }
                }
              } else {
                await api.exploreUnfavorite({
                  siteId: post.siteId,
                  remoteId: post.remoteId
                });
                actual = false;
              }
              if (desired && refreshGalleryMatches) {
                galleryMatchAttemptsRef.current.clear();
                setGalleryMatchRevision((current) => current + 1);
              }
              continue;
            }

            if (deferredFavoriteVoteRef.current.has(key)) {
              const desiredVote = deferredFavoriteVoteRef.current.get(key)!;
              if (desiredVote === remoteVote) break;
              try {
                await api.exploreVote({
                  siteId: post.siteId,
                  remoteId: post.remoteId,
                  score: desiredVote ?? 0,
                  previousScore:
                    desiredVote === null ? remoteVote ?? undefined : undefined
                });
                remoteVote = desiredVote;
                continue;
              } catch (error) {
                setVotedKeys((current) =>
                  new Map(current).set(key, remoteVote)
                );
                addToScore(key, voteDelta(desiredVote, remoteVote ?? 0));
                notifyActionError(`Could not save your vote on ${post.siteName}`, error);
                deferredFavoriteVoteRef.current.delete(key);
              }
            }
            break;
          }
        } catch (err) {
          favoriteDesiredRef.current.set(key, actual);
          setFavoriteOverrides((current) => new Map(current).set(key, actual));
          recordFavorite(key, actual);
          rollbackAutoVote();
          notifyActionError(`Could not update the favorite on ${post.siteName}`, err);
        } finally {
          if (optimisticAutoVote && !favoriteWasSent && !actual) {
            rollbackAutoVote();
          }
          favoriteWorkersRef.current.delete(key);
          deferredFavoriteVoteRef.current.delete(key);
          setPendingFavoriteKey((current) => current === key ? null : current);
        }
      })();
      favoriteWorkersRef.current.set(key, worker);
      await worker;
      // A failure puts the desired state back to what the site has.
      return favoriteDesiredRef.current.get(key) === desired;
    },
    [
      addToScore,
      autoVoteOnFavorite,
      favoriteEveryMatchedCopy,
      isFavorited,
      posts,
      recordFavorite,
      siteById,
      voteOf
    ]
  );

  useEffect(() => {
    if (!favoriteEveryMatchedCopy) {
      automaticFavoriteGenerationRef.current += 1;
      automaticFavoriteQueueRef.current.length = 0;
      return;
    }
    const targets = automaticDuplicateFavoriteTargets(
      posts,
      isFavorited,
      (post) => siteById.get(post.siteId)?.canFavorite ?? false
    ).filter(
      (post) => !automaticFavoriteAttemptsRef.current.has(explorePostKey(post))
    );
    if (!targets.length) return;

    const generation = automaticFavoriteGenerationRef.current;
    for (const post of targets) {
      automaticFavoriteAttemptsRef.current.add(explorePostKey(post));
      automaticFavoriteQueueRef.current.push({ generation, post });
    }
    if (automaticFavoriteWorkerRef.current) return;
    const worker = drainAutomaticFavoriteQueue(
      automaticFavoriteQueueRef.current,
      () => automaticFavoriteGenerationRef.current,
      async (post) => {
        await toggleFavorite(post, false, false);
      }
    ).finally(() => {
      if (automaticFavoriteWorkerRef.current === worker) {
        automaticFavoriteWorkerRef.current = null;
      }
    });
    automaticFavoriteWorkerRef.current = worker;
  }, [favoriteEveryMatchedCopy, isFavorited, posts, siteById, toggleFavorite]);

  return {
    isFavorited,
    voteOf,
    pendingVoteKeys,
    pendingFavoriteKey,
    votePost,
    toggleFavorite,
    forgetAutomaticFavorites
  };
}
