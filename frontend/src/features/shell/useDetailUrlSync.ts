import type { useNavigate } from '@tanstack/react-router';
import { useCallback, useEffect, useRef, type MutableRefObject } from 'react';
import { toast } from 'sonner';

import { getDetailUrlSyncAction } from './galleryDetailSync';

import { api, type FileItem } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

type Input = {
  onGalleryRoute: boolean;
  urlFileId: string | undefined;
  fullscreen: boolean;
  selectedFile: FileItem | null;
  galleryFiles: readonly FileItem[];
  openFile: (file: FileItem) => void;
  closeFile: (options: { syncUrl: boolean }) => void;
  navigate: ReturnType<typeof useNavigate>;
  /** Whether this app pushed the history entry the open file sits on; closing pops it. */
  detailEntryPushedRef: MutableRefObject<boolean>;
};

/**
 * Asks the core for a file the URL names but no loaded page holds. A failed lookup is not asked
 * again until the URL changes or the person retries from the toast, so gallery updates cannot loop it.
 */
function useFileLookup({ urlFileId, selectedFile, openFile, navigate }: Pick<Input, 'urlFileId' | 'selectedFile' | 'openFile' | 'navigate'>) {
  const lookupRef = useRef<string | null>(null);
  const latestUrlFileIdRef = useRef(urlFileId);
  latestUrlFileIdRef.current = urlFileId;
  const selectedIdRef = useRef(selectedFile?.id);
  selectedIdRef.current = selectedFile?.id;
  // Before the sync effect: coming back to a file whose lookup failed asks again.
  useEffect(() => {
    if (lookupRef.current !== urlFileId) lookupRef.current = null;
  }, [urlFileId]);
  const lookUp = useCallback(
    (fileId: string) => {
      if (lookupRef.current === fileId) return;
      lookupRef.current = fileId;
      api.getFile(fileId).then(
        (file) => {
          if (lookupRef.current === fileId) lookupRef.current = null;
          // The person moved on, or the gallery's next page brought the file first.
          if (latestUrlFileIdRef.current !== fileId || selectedIdRef.current === fileId) return;
          if (file) {
            openFile(file);
            return;
          }
          toast.error('This file is no longer in your library');
          void navigate({ to: '/app/gallery', replace: true, search: { fileId: undefined, fs: undefined } });
        },
        (error: Error) => {
          if (latestUrlFileIdRef.current !== fileId) return;
          toast.error(`Could not open this file: ${error.message}`, {
            action: {
              label: 'Open the file again',
              onClick: () => {
                lookupRef.current = null;
                lookUp(fileId);
              }
            }
          });
        }
      );
    },
    [navigate, openFile]
  );
  return lookUp;
}

/**
 * Keeps the gallery's `fileId` and `fs` search params and the open file in step, in one effect
 * deciding one action per pass (see galleryDetailSync.ts for why).
 */
export function useDetailUrlSync(input: Input) {
  const { onGalleryRoute, urlFileId, fullscreen, selectedFile, galleryFiles, openFile, closeFile, navigate, detailEntryPushedRef } = input;
  const lookUp = useFileLookup(input);
  // Starts unset even on a deep link: the first pass must read as "the URL just gained a file"
  // so it opens it, rather than as a steady URL with no selection, which would clear the link.
  const previousUrlFileIdRef = useRef<string | undefined>(undefined);
  const previousFullscreenRef = useRef(false);

  useEffect(() => {
    if (!onGalleryRoute) return;
    const action = getDetailUrlSyncAction({
      urlFileId,
      previousUrlFileId: previousUrlFileIdRef.current,
      selectedFileId: selectedFile?.id,
      exitedFullscreen: previousFullscreenRef.current && !fullscreen
    });

    if (action.type === 'open') {
      if (useExploreUiStore.getState().fileOpensFromHistory) detailEntryPushedRef.current = true;
      const match = galleryFiles.find((file) => file.id === action.fileId);
      // Not in the pages loaded so far, and it may never be: ask for it by id.
      // Leaving the refs untouched keeps this pass's answer 'open' until it arrives.
      if (!match) {
        lookUp(action.fileId);
        return;
      }
      openFile(match);
    } else if (action.type === 'close') {
      detailEntryPushedRef.current = false;
      closeFile({ syncUrl: false });
    } else if (action.type === 'mirror-url') {
      if (action.mode === 'push') detailEntryPushedRef.current = true;
      void navigate({
        to: '/app/gallery',
        replace: action.mode === 'replace',
        // Swiping between files inside fullscreen must stay in fullscreen;
        // entering the detail view never starts in it.
        search: { fileId: action.fileId, fs: action.mode === 'replace' && fullscreen ? true : undefined }
      });
    } else if (action.type === 'clear-url') {
      detailEntryPushedRef.current = false;
      void navigate({ to: '/app/gallery', replace: true, search: { fileId: undefined, fs: undefined } });
    }

    previousUrlFileIdRef.current = urlFileId;
    previousFullscreenRef.current = fullscreen;
  }, [closeFile, detailEntryPushedRef, fullscreen, selectedFile, galleryFiles, lookUp, navigate, onGalleryRoute, openFile, urlFileId]);
}

/**
 * Mirrors the open file's star and location onto its gallery tile. Driving this off the rendered
 * value covers the optimistic patch, an undo and the server's answer through one path.
 */
export function useMirrorOpenFile(file: FileItem | null, updateFile: (id: string, patch: Partial<FileItem>) => void) {
  const id = file?.id;
  const stars = file?.stars;
  const nextStarAt = file?.nextStarAt;
  const location = file?.locationType;
  useEffect(() => {
    if (!id || stars === undefined) return;
    updateFile(id, { stars, nextStarAt: nextStarAt ?? null });
  }, [id, nextStarAt, stars, updateFile]);
  // Keeping a file from the panel downloads it, so its tile loses the cloud mark.
  useEffect(() => {
    if (!id || !location) return;
    updateFile(id, { locationType: location });
  }, [id, location, updateFile]);
}
