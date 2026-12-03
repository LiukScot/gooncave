import { useCallback, useRef, useState } from 'react';

/**
 * Files deleted with an undo still pending. The server lists them until the delete is sent, so
 * every list leaves them out only when it is shown. Once a delete is sent the next request is
 * answered after it, and lists such a file only if it was restored from the trash, where a file
 * keeps its id: `dropSentDeletes` hands those ids to `onDropSent` and stops hiding them.
 */
export function useHiddenFiles(onDropSent: (sent: ReadonlySet<string>) => void) {
  const [hiddenFiles, setHiddenFiles] = useState<ReadonlySet<string>>(() => new Set<string>());
  /** `hiddenFiles` as a request in flight must see it. */
  const hiddenFilesRef = useRef(hiddenFiles);
  const sentDeletesRef = useRef(new Set<string>());

  const changeHidden = useCallback((change: (ids: Set<string>) => void) => {
    const next = new Set(hiddenFilesRef.current);
    change(next);
    hiddenFilesRef.current = next;
    setHiddenFiles(next);
  }, []);

  const dropSentDeletes = useCallback(() => {
    const sent = sentDeletesRef.current;
    if (!sent.size) return;
    sentDeletesRef.current = new Set();
    onDropSent(sent);
    changeHidden((ids) => sent.forEach((id) => ids.delete(id)));
  }, [changeHidden, onDropSent]);

  const hideFile = useCallback(
    (fileId: string) => {
      // Restored from the trash since an earlier delete was sent, and now deleted again.
      sentDeletesRef.current.delete(fileId);
      changeHidden((ids) => ids.add(fileId));
    },
    [changeHidden]
  );

  const restoreFile = useCallback(
    (fileId: string) => changeHidden((ids) => ids.delete(fileId)),
    [changeHidden]
  );

  const markDeleteSent = useCallback((fileId: string) => {
    sentDeletesRef.current.add(fileId);
  }, []);

  return { hiddenFiles, hiddenFilesRef, dropSentDeletes, hideFile, restoreFile, markDeleteSent };
}
