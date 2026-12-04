import { useNavigate, useRouter } from '@tanstack/react-router';
import type { MutableRefObject } from 'react';

import type { FileItem } from '@/api';
import { poolBack } from '@/features/pools/PoolHeaderActions';
import { useEdgeSwipeBack } from '@/lib/edgeSwipeBack';
import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * The swipes from the left edge that the shell owns: over a Gallery file, back to the grid,
 * and over a pool page, back to the grid the pool was opened from. Both live in the shell
 * because the release of the finger must find the hook after the page under it has gone.
 */
export function useGalleryEdgeSwipeBack({
  pathname,
  fullscreen,
  selectedFileRef,
  entryPushedRef,
  closeDetail
}: {
  pathname: string;
  fullscreen: boolean;
  selectedFileRef: MutableRefObject<FileItem | null>;
  /** Whether opening the file pushed a history entry; a swipe forward pushes it again. */
  entryPushedRef: MutableRefObject<boolean>;
  closeDetail: () => void;
}): void {
  const navigate = useNavigate();
  const router = useRouter();

  useEdgeSwipeBack(
    () => {
      const file = selectedFileRef.current;
      if (pathname !== '/app/gallery' || !file || fullscreen) return false;
      if (entryPushedRef.current) return true;
      return {
        leave: closeDetail,
        stay: () => {
          void navigate({
            to: '/app/gallery',
            replace: true,
            search: { fileId: file.id, fs: undefined }
          });
        }
      };
    },
    // Going forward again reopens the file from the URL, which is not a push.
    () => {
      entryPushedRef.current = true;
    }
  );

  // A pool's back leads to the grid it was opened from (PoolBackButton), not to
  // the post before it in history.
  useEdgeSwipeBack(() => {
    if (pathname !== '/app/pool') return false;
    const { to, search } = poolBack(useExploreUiStore.getState().poolOrigin);
    return {
      leave: () => {
        void navigate({ to, search });
      },
      stay: () => router.history.back()
    };
  });
}
