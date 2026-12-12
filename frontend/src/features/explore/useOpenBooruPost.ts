import { useLocation, useNavigate, useRouter } from '@tanstack/react-router';
import { useCallback } from 'react';

import { explorePostKey } from './navSequence';

import type { ExploreFeed, ExplorePost } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * Shows a booru post in explore's detail view. The post travels as an object
 * rather than as an id in the URL because explore's results do not hold it,
 * and searching them for it would find nothing.
 *
 * `anchors` decides whether the reader's place in the sequence travels with
 * it — see pendingPost in the explore UI store.
 */
const useShowPostInExplore = (
  anchors: boolean
): ((post: ExplorePost) => void) => {
  const navigate = useNavigate();
  const pathname = useLocation({ select: (state) => state.pathname });
  const setPendingPost = useExploreUiStore((state) => state.setPendingPost);
  const setExcursionNav = useExploreUiStore(
    (state) => state.setExcursionNav
  );
  return useCallback(
    (post: ExplorePost) => {
      setPendingPost({ post, anchors });
      if (pathname === '/app/gallery') {
        setExcursionNav(useExploreUiStore.getState().galleryBridge);
      } else if (anchors) {
        setExcursionNav(null);
      }
      void navigate({
        to: '/app/explore',
        replace: !anchors,
        search: (previous: { feed?: ExploreFeed }) => ({
          post: explorePostKey(post),
          feed: previous.feed
        })
      });
    },
    [anchors, navigate, pathname, setExcursionNav, setPendingPost]
  );
};

/**
 * Opens a post the reader looks *aside* to from a detail view: a pool's Prev or Next, or a
 * parent or child in the related-posts strip. Their place in what they were reading does not
 * move, so the arrows carry on from beside the post they had actually opened.
 *
 * From a Library file, a post already saved opens its saved copy beside the file, and the
 * arrows keep counting from the file the reader opened. Any other post, and every post opened
 * from explore, shows in explore's detail view: a reader turning the page of a comic in explore
 * wants the page, not a jump into the Library.
 */
export const useOpenNearbyPost = (): ((post: ExplorePost) => Promise<void>) => {
  const showInExplore = useShowPostInExplore(false);
  const pathname = useLocation({ select: (state) => state.pathname });
  const openLibraryAside = useExploreUiStore((state) => state.openLibraryAside);
  return useCallback(
    async (post: ExplorePost) => {
      const fileId = post.libraryFileId;
      const opened =
        pathname === '/app/gallery' &&
        fileId &&
        openLibraryAside !== null &&
        (await openLibraryAside(fileId).catch((err: Error) => {
          console.warn(`[library] could not open the saved copy of ${post.remoteId}: ${err.message}`);
          return false;
        }));
      if (!opened) showInExplore(post);
    },
    [openLibraryAside, pathname, showInExplore]
  );
};

/**
 * Opens a page from the pool gallery, with the pool as the sequence the
 * detail view moves through: from here the arrows and the swipe turn the
 * pool's pages, and closing returns to the pool.
 */
export const useOpenPoolPage = (): ((
  pool: { siteId: string; poolId: string; postIds: string[] },
  posts: ExplorePost[],
  post: ExplorePost
) => void) => {
  const showAsPlace = useShowPostInExplore(true);
  const setPoolContext = useExploreUiStore((state) => state.setPoolContext);
  return useCallback(
    (pool, posts, post) => {
      setPoolContext({ ...pool, posts });
      showAsPlace(post);
    },
    [setPoolContext, showAsPlace]
  );
};

/**
 * Opens a post found by pasting its link into Gallery's search. It is pushed over the gallery,
 * which stays where it was: Back, the back button and the swipe all return to it.
 */
export const useOpenPostOverGallery = (): ((post: ExplorePost) => void) => {
  const navigate = useNavigate();
  const router = useRouter();
  return useCallback(
    (post: ExplorePost) => {
      const store = useExploreUiStore.getState();
      store.setPendingPost({ post, anchors: false });
      store.setExcursionNav({
        backLabel: 'Back to library',
        hasPrev: false,
        hasNext: false,
        goRelative: () => undefined,
        close: () => router.history.back(),
        returnsByBack: true
      });
      void navigate({ to: '/app/explore', search: { post: explorePostKey(post) } });
    },
    [navigate, router]
  );
};
