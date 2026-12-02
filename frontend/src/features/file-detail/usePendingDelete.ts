import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';

import type { FetchState } from './FileDetailPanel';
import { deleteFileConfirmation } from './fileDetailText';

import type { BooruSite, FileItem } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { useDeleteFile } from '@/hooks/files';

/**
 * How long a delete stays undoable before the file is actually removed from
 * disk. Longer than the star's window: a wrong delete cannot be re-done.
 */
const DELETE_UNDO_WINDOW_MS = 8_000;

/**
 * A delete is applied to the list at once and sent when the undo window
 * closes, the same shape the star uses — there is no undelete endpoint, so
 * not having sent it yet is what makes Undo possible at all.
 */
export function usePendingDelete({
  files,
  selectedFile,
  setSelectedFile,
  closeFile,
  sites,
  sitesKnown,
  trashDays,
  onFileDeleted,
  onDeleteSent,
  onFileRestored
}: {
  files: FileItem[];
  selectedFile: FileItem | null;
  setSelectedFile: (file: FileItem) => void;
  closeFile: () => void;
  sites: BooruSite[];
  sitesKnown: boolean;
  /** Null when the trash is off and a delete is for good at once. */
  trashDays: number | null;
  onFileDeleted: (fileId: string) => void;
  onDeleteSent: (fileId: string) => void;
  onFileRestored: (fileId: string) => void;
}) {
  const deleteFileMutation = useDeleteFile();
  const confirm = useConfirm();
  const [deleteState, setDeleteState] = useState<FetchState>({ loading: false, error: null });
  const pendingDeleteRef = useRef<{ fileId: string; timer: number } | null>(null);

  const commitDelete = useCallback(() => {
    const pending = pendingDeleteRef.current;
    if (!pending) return;
    window.clearTimeout(pending.timer);
    pendingDeleteRef.current = null;
    setDeleteState({ loading: true, error: null });
    deleteFileMutation
      .mutateAsync(pending.fileId)
      .then((result) => {
        setDeleteState({ loading: false, error: null });
        onDeleteSent(pending.fileId);
        if (result.errors?.length) {
          // The file IS deleted; these are post-delete cleanup issues. The
          // backend prefixes each (e.g. "Unfavorite …", "Thumb delete …"), so
          // surface them verbatim instead of mislabelling them all as a remote
          // favorite failure.
          toast.warning('Deleted, but some cleanup steps failed', {
            description: result.errors.join('\n')
          });
        }
      })
      .catch((err: Error) => {
        setDeleteState({ loading: false, error: null });
        // The file is still on disk, so the list must show it again.
        onFileRestored(pending.fileId);
        toast.error('Delete failed', { description: err.message });
      });
  }, [deleteFileMutation, onDeleteSent, onFileRestored]);

  const commitDeleteRef = useRef(commitDelete);
  useEffect(() => {
    commitDeleteRef.current = commitDelete;
  }, [commitDelete]);

  // Leaving the page must send the pending delete rather than drop it.
  useEffect(() => () => commitDeleteRef.current(), []);

  const undoDelete = useCallback(() => {
    const pending = pendingDeleteRef.current;
    if (!pending) return;
    window.clearTimeout(pending.timer);
    pendingDeleteRef.current = null;
    onFileRestored(pending.fileId);
  }, [onFileRestored]);

  const onDeleteFile = useCallback(
    async (fileId: string) => {
      const index = files.findIndex((file) => file.id === fileId);
      const isOpen = selectedFile?.id === fileId;
      // Opened from its address, a file can sit in a page the gallery has not
      // loaded: index stays -1 and no neighbour can open in its place.
      const file = index === -1 ? (isOpen ? selectedFile : null) : files[index];
      if (!file) return;
      const confirmed = await confirm(
        deleteFileConfirmation(file.favoriteProviders, sites, sitesKnown, trashDays),
        { title: 'Delete file', confirmLabel: 'Delete', destructive: true }
      );
      if (!confirmed) return;
      // Only one delete waits at a time: a second one sends the first.
      commitDeleteRef.current();
      const nextFile = isOpen && index !== -1 ? (files[index + 1] ?? files[index - 1] ?? null) : null;
      onFileDeleted(fileId);
      if (isOpen) {
        if (nextFile) setSelectedFile(nextFile);
        else closeFile();
      }
      const timer = window.setTimeout(() => commitDeleteRef.current(), DELETE_UNDO_WINDOW_MS);
      pendingDeleteRef.current = { fileId, timer };
      toast.success(trashDays === null ? 'File deleted' : 'Moved to the trash', {
        duration: DELETE_UNDO_WINDOW_MS,
        action: { label: 'Undo', onClick: undoDelete }
      });
    },
    [files, selectedFile, setSelectedFile, closeFile, confirm, onFileDeleted, undoDelete, sites, sitesKnown, trashDays]
  );

  return { deleteState, onDeleteFile };
}
