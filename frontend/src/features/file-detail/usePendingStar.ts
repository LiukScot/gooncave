import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';

import type { FetchState } from './FileDetailPanel';
import { canGiveStar, STAR_COOLDOWN_MS, STAR_UNDO_WINDOW_MS } from './star';

import type { FileItem } from '@/api';
import { notifyActionError } from '@/features/explore/actionToast';
import { useStarFile } from '@/hooks/files';

type StarFields = Pick<FileItem, 'stars' | 'nextStarAt'>;

/**
 * A star is held locally for STAR_UNDO_WINDOW_MS before it is sent, which
 * is what makes "Undo" possible without an undo endpoint (and without a way
 * to bypass the server-side cooldown).
 */
export function usePendingStar(
  selectedFile: FileItem | null,
  setSelectedFile: Dispatch<SetStateAction<FileItem | null>>
) {
  const starFileMutation = useStarFile();
  const [starState, setStarState] = useState<FetchState>({ loading: false, error: null });
  const [pendingStar, setPendingStar] = useState(false);
  const pendingStarRef = useRef<{ fileId: string; previous: StarFields; timer: number } | null>(null);
  const commitStarRef = useRef<() => void>(() => {});

  const patchFile = useCallback(
    (fileId: string, patch: (file: FileItem) => StarFields) =>
      setSelectedFile((prev) => (prev && prev.id === fileId ? { ...prev, ...patch(prev) } : prev)),
    [setSelectedFile]
  );

  /** Ends the undo window: forgets the pending star and hands it back, if there was one. */
  const takePending = useCallback(() => {
    const pending = pendingStarRef.current;
    if (!pending) return null;
    window.clearTimeout(pending.timer);
    pendingStarRef.current = null;
    setPendingStar(false);
    return pending;
  }, []);

  const commitStar = useCallback(() => {
    const pending = takePending();
    if (!pending) return;
    setStarState({ loading: true, error: null });
    starFileMutation
      .mutateAsync(pending.fileId)
      .then((resp) => {
        patchFile(pending.fileId, () => ({ stars: resp.stars, nextStarAt: resp.nextStarAt }));
        setStarState({ loading: false, error: null });
      })
      .catch((err: Error) => {
        patchFile(pending.fileId, () => pending.previous);
        notifyActionError('Could not give the star', err);
        setStarState({ loading: false, error: null });
      });
  }, [starFileMutation, patchFile, takePending]);

  useEffect(() => {
    commitStarRef.current = commitStar;
  }, [commitStar]);

  // Leaving the file (swipe, close, unmount) must send the pending star
  // rather than drop it silently.
  useEffect(() => {
    if (pendingStarRef.current && pendingStarRef.current.fileId !== selectedFile?.id) {
      commitStarRef.current();
    }
  }, [selectedFile?.id]);

  useEffect(() => () => commitStarRef.current(), []);

  const onGiveStar = useCallback(() => {
    if (!selectedFile || pendingStarRef.current) return;
    if (!canGiveStar(selectedFile, Date.now())) return;
    const fileId = selectedFile.id;
    const previous = { stars: selectedFile.stars, nextStarAt: selectedFile.nextStarAt };
    setStarState({ loading: false, error: null });
    patchFile(fileId, (prev) => ({
      stars: prev.stars + 1,
      nextStarAt: new Date(Date.now() + STAR_COOLDOWN_MS).toISOString()
    }));
    const timer = window.setTimeout(() => commitStarRef.current(), STAR_UNDO_WINDOW_MS);
    pendingStarRef.current = { fileId, previous, timer };
    setPendingStar(true);
  }, [selectedFile, patchFile]);

  const onUndoStar = useCallback(() => {
    const pending = takePending();
    if (pending) patchFile(pending.fileId, () => pending.previous);
  }, [patchFile, takePending]);

  return { starState, pendingStar, onGiveStar, onUndoStar };
}
