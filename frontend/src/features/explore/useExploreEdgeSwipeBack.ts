import { useNavigate, useRouter } from '@tanstack/react-router';
import { useRef, type MutableRefObject } from 'react';

import { detailBack } from './detailBack';
import { explorePostKey } from './navSequence';

import type { ExploreFeed, ExplorePost } from '@/api';
import { useEdgeSwipeBack } from '@/lib/edgeSwipeBack';
import { type GalleryExcursionNav, useExploreUiStore } from '@/stores/exploreUiStore';

type PoolContext = ReturnType<typeof useExploreUiStore.getState>['poolContext'];

/**
 * The swipe from the left edge over an open post: back where the close button goes, or, when
 * that is a plain history step, the browser's own back. A short swipe that returns forward puts
 * the post and its context back. Returns the post the last swipe started on.
 */
export function useExploreEdgeSwipeBack({
  enabled,
  feed,
  selectedPost,
  setSelectedPost,
  poolContext,
  setPoolContext,
  excursionNav,
  setExcursionNav,
  setPendingPost,
  anchorKey,
  entryPushedRef,
  leave
}: {
  enabled: boolean;
  feed?: ExploreFeed;
  selectedPost: ExplorePost | null;
  setSelectedPost: (post: ExplorePost | null) => void;
  poolContext: PoolContext;
  setPoolContext: (context: PoolContext) => void;
  excursionNav: GalleryExcursionNav | null;
  setExcursionNav: (nav: GalleryExcursionNav | null) => void;
  setPendingPost: ReturnType<typeof useExploreUiStore.getState>['setPendingPost'];
  anchorKey: string | null;
  /** Whether opening the post pushed a history entry; a swipe forward pushes it again. */
  entryPushedRef: MutableRefObject<boolean>;
  leave: () => void;
}) {
  const navigate = useNavigate();
  const router = useRouter();
  const swipedPostRef = useRef<ExplorePost | null>(null);

  useEdgeSwipeBack(
    () => {
      if (!enabled || !selectedPost) return false;
      // The panel owns this state, and fullscreen is left with its own button.
      if (document.querySelector('.file-detail-media-wrap.is-fullscreen')) return false;
      const post = selectedPost;
      swipedPostRef.current = post;
      const back = detailBack({
        inPool: Boolean(poolContext),
        excursion: excursionNav,
        entryPushed: entryPushedRef.current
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
      entryPushedRef.current = true;
    }
  );

  return swipedPostRef;
}
