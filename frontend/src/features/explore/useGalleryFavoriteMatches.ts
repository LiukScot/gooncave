import { useCallback, useEffect, useRef, useState, type Dispatch, type MutableRefObject, type SetStateAction } from 'react';

import { notifyActionError } from './actionToast';
import { galleryMatchBatches } from './automaticDuplicateFavorites';
import { explorePostKey } from './navSequence';

import { api, type ExplorePost } from '@/api';

/** A post worth asking about: it has a picture to compare, and favoriting it is still open. */
const mayMatchGalleryFavorite = (
  post: ExplorePost,
  isFavorited: (post: ExplorePost) => boolean,
  siteById: ReadonlyMap<string, { canFavorite: boolean }>
): boolean =>
  Boolean(
    post.matchPreviewUrl &&
    !post.galleryFavoriteMatch &&
    !post.favoriteDeclined &&
    !isFavorited(post) &&
    siteById.get(post.siteId)?.canFavorite
  );

/**
 * Marks the posts that show a picture already favorited in the Gallery, so
 * favoriting every matched copy can favorite them too. Each post is asked once
 * until `recheck` (a new favorite may match more) or `forget` (new results).
 */
export function useGalleryFavoriteMatches({
  enabled,
  posts,
  setPosts,
  isFavorited,
  siteById,
  generationRef
}: {
  enabled: boolean;
  posts: ExplorePost[];
  setPosts: Dispatch<SetStateAction<ExplorePost[]>>;
  isFavorited: (post: ExplorePost) => boolean;
  siteById: ReadonlyMap<string, { canFavorite: boolean }>;
  /** Bumped when the results are replaced: answers for the old ones are dropped. */
  generationRef: MutableRefObject<number>;
}) {
  const attemptsRef = useRef(new Set<string>());
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    if (!enabled) {
      attemptsRef.current.clear();
      return;
    }
    const candidates = posts.filter(
      (post) =>
        mayMatchGalleryFavorite(post, isFavorited, siteById) && !attemptsRef.current.has(explorePostKey(post))
    );
    if (!candidates.length) return;

    for (const post of candidates) attemptsRef.current.add(explorePostKey(post));
    const generation = generationRef.current;
    void (async () => {
      for (const batch of galleryMatchBatches(candidates)) {
        if (generation !== generationRef.current) return;
        const { keys } = await api.exploreGalleryMatches(batch);
        if (generation !== generationRef.current) return;
        const matched = new Set(keys);
        if (matched.size) {
          setPosts((current) =>
            current.map((post) => (matched.has(explorePostKey(post)) ? { ...post, galleryFavoriteMatch: true } : post))
          );
        }
      }
    })().catch((error) => {
      if (generation !== generationRef.current) return;
      notifyActionError('Could not check your gallery for matches', error);
    });
  }, [enabled, generationRef, revision, isFavorited, posts, setPosts, siteById]);

  const recheck = useCallback(() => {
    attemptsRef.current.clear();
    setRevision((current) => current + 1);
  }, []);
  const forget = useCallback(() => attemptsRef.current.clear(), []);

  return { recheck, forget };
}
