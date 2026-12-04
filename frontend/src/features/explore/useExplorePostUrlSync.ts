import { useNavigate } from '@tanstack/react-router';
import { useEffect, useRef, type MutableRefObject } from 'react';

import { explorePostKey } from './navSequence';

import type { ExplorePost } from '@/api';
import { getDetailUrlSyncAction } from '@/features/shell/galleryDetailSync';
import { transitionView } from '@/lib/viewTransitions';
import type { useExploreUiStore } from '@/stores/exploreUiStore';

type PendingPost = ReturnType<typeof useExploreUiStore.getState>['pendingPost'];

/**
 * Keeps the open post and `?post=` in the URL in step, so the browser's back button returns to
 * the results instead of leaving Explore. Same single-action rule as the gallery
 * (getDetailUrlSyncAction), so a change can never bounce between the two sides.
 */
export function useExplorePostUrlSync({
  enabled,
  urlPostKey,
  pendingPost,
  posts,
  selectedPost,
  setSelectedPost,
  stepTo,
  swipedPostRef,
  entryPushedRef,
  closeRequestedRef
}: {
  enabled: boolean;
  urlPostKey: string | undefined;
  /** A post handed over from another page; its own effect opens it. */
  pendingPost: PendingPost;
  posts: ExplorePost[];
  selectedPost: ExplorePost | null;
  setSelectedPost: (post: ExplorePost | null) => void;
  stepTo: (post: ExplorePost) => void;
  /** The post the last edge swipe started on, which the results may not hold. */
  swipedPostRef: MutableRefObject<ExplorePost | null>;
  /** Whether opening the post pushed a history entry. */
  entryPushedRef: MutableRefObject<boolean>;
  /** Set by a close asked for in the app, so the URL's close animates. */
  closeRequestedRef: MutableRefObject<boolean>;
}) {
  const navigate = useNavigate();
  const previousUrlPostKeyRef = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (!enabled) return;
    if (pendingPost && explorePostKey(pendingPost.post) === urlPostKey) return;
    const action = getDetailUrlSyncAction({
      urlFileId: urlPostKey,
      previousUrlFileId: previousUrlPostKeyRef.current,
      selectedFileId: selectedPost ? explorePostKey(selectedPost) : undefined
    });

    if (action.type === 'open') {
      const match = posts.find((post) => explorePostKey(post) === action.fileId);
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
      entryPushedRef.current = false;
      if (closeRequestedRef.current) {
        closeRequestedRef.current = false;
        transitionView('detail-close', () => setSelectedPost(null));
      } else {
        setSelectedPost(null);
      }
    } else if (action.type === 'mirror-url') {
      if (action.mode === 'push') entryPushedRef.current = true;
      void navigate({
        to: '/app/explore',
        replace: action.mode === 'replace',
        search: (previous) => ({ ...previous, post: action.fileId })
      });
    } else if (action.type === 'clear-url') {
      entryPushedRef.current = false;
      void navigate({
        to: '/app/explore',
        replace: true,
        search: (previous) => ({ ...previous, post: undefined })
      });
    }

    previousUrlPostKeyRef.current = urlPostKey;
  }, [
    closeRequestedRef,
    enabled,
    entryPushedRef,
    navigate,
    pendingPost,
    posts,
    selectedPost,
    setSelectedPost,
    stepTo,
    swipedPostRef,
    urlPostKey
  ]);
}
