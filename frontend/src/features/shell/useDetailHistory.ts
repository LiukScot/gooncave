import { useNavigate, useRouter } from '@tanstack/react-router';
import { useCallback, useEffect, useRef } from 'react';

import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * Closing the Gallery detail and switching fullscreen through the URL. Each tracks whether it
 * pushed its own history entry, so leaving pops that entry instead of stacking a replace on top:
 * otherwise open/close cycles pile up entries and the back gesture needs one press per cycle.
 * `fileId` reads the open file now, for the renders before the URL carries it.
 */
export function useDetailHistory({
  urlFileId,
  fullscreen,
  fileId
}: {
  urlFileId: string | undefined;
  fullscreen: boolean;
  fileId: () => string | undefined;
}) {
  const navigate = useNavigate();
  const router = useRouter();
  const detailEntryPushedRef = useRef(false);
  const fullscreenEntryPushedRef = useRef(false);

  // Only react to the URL *losing* the state (back button, or a replace that
  // dropped our entry). Checking during render would clobber the flag on the
  // re-render that happens between the click and the navigation committing.
  useEffect(() => {
    if (urlFileId) return;
    detailEntryPushedRef.current = false;
    useExploreUiStore.setState({ fileOpensFromHistory: false });
  }, [urlFileId]);

  useEffect(() => {
    if (!fullscreen) fullscreenEntryPushedRef.current = false;
  }, [fullscreen]);

  const closeDetail = useCallback(() => {
    if (detailEntryPushedRef.current) {
      detailEntryPushedRef.current = false;
      router.history.back();
      return;
    }
    void navigate({
      to: '/app/gallery',
      replace: true,
      search: { fileId: undefined, fs: undefined }
    });
  }, [navigate, router]);

  const setFullscreen = useCallback(
    (next: boolean) => {
      // The URL-sync effect writes fileId asynchronously after a file opens, so urlFileId can
      // still be undefined for a render or two. Entering fullscreen right after opening a file
      // must not drop the id from the URL.
      const id = urlFileId ?? fileId();
      if (next) {
        fullscreenEntryPushedRef.current = true;
        void navigate({ to: '/app/gallery', search: { fileId: id, fs: true } });
        return;
      }
      if (fullscreenEntryPushedRef.current) {
        fullscreenEntryPushedRef.current = false;
        router.history.back();
        return;
      }
      void navigate({ to: '/app/gallery', replace: true, search: { fileId: id, fs: undefined } });
    },
    [fileId, navigate, router, urlFileId]
  );

  return { detailEntryPushedRef, closeDetail, setFullscreen };
}
