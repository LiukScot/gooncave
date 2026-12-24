import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useRef } from 'react';

import { api } from '@/api';
import { localDayKey } from '@/lib/format';
import { useErrorToast } from '@/lib/useErrorToast';

const PROGRESS_KEY = ['library', 'progress'] as const;
const count = (value: number) => new Intl.NumberFormat().format(value);

/** What an import still has to do: details wait for the library scan, or for files this device lacks. */
function ImportProgress() {
  const progress = useQuery({
    queryKey: PROGRESS_KEY,
    queryFn: api.getLibraryProgress,
    refetchInterval: (query) => (query.state.data?.waiting ? 3000 : false)
  });
  const value = progress.data;
  if (!value) return null;
  // `found` stays 0 until the first walk of the library folder after start finishes.
  const counting = value.scanning && value.found === 0;
  const reading = value.scanning && value.files < value.found;
  if (value.waiting === 0 || !(counting || reading)) {
    return (
      <p className="text-sm mt-2" role="status">
        {value.waiting === 0
          ? 'Imported. Everything in the file is now on this device.'
          : 'Imported. Tags and stars of files or sites that are not on this device appear when you add them.'}
      </p>
    );
  }
  return (
    <div className="mt-3" role="status">
      <p className="text-sm">
        {counting
          ? 'Counting the files in the library folder…'
          : `Reading library files: ${count(value.files)} of ${count(value.found)}`}
      </p>
      {counting ? (
        <progress className="progress mt-2" aria-label="Library files read" />
      ) : (
        <progress className="progress mt-2" aria-label="Library files read" max={value.found} value={value.files} />
      )}
      <p className="text-muted-foreground text-xs mt-2">
        Tags, stars and favorites appear as GoonCave reads each file. Closing GoonCave pauses the work until the
        next start.
      </p>
    </div>
  );
}

function saveFile(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.rel = 'noopener';
  document.body.appendChild(link);
  link.click();
  link.remove();
  // The webview may still be reading the blob when click() returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

export function BackupFile() {
  const client = useQueryClient();
  const picker = useRef<HTMLInputElement>(null);
  const download = useMutation({
    mutationFn: async () => {
      const name = `gooncave-backup-${localDayKey(new Date())}.json.gz`;
      saveFile(await api.downloadBackup(), name);
      return name;
    }
  });
  const restore = useMutation({
    mutationFn: api.importBackup,
    // Stars, tags and favorites may have changed on every screen.
    onSuccess: () => void client.invalidateQueries()
  });
  useErrorToast(download.error ?? restore.error);

  return (
    <div className="list-group-item">
      <p className="text-muted-foreground text-xs">
        Saves tags, stars, favorites, read marks, sources and settings, without passwords, keys or media files.
        Importing never deletes anything.
      </p>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button className="btn btn-outline-light btn-sm" type="button" disabled={download.isPending}
          onClick={() => download.mutate()}>
          {download.isPending ? 'Preparing the backup…' : 'Download backup'}
        </button>
        <button className="btn btn-outline-light btn-sm" type="button" disabled={restore.isPending}
          onClick={() => picker.current?.click()}>
          {restore.isPending ? 'Importing…' : 'Import backup'}
        </button>
        <input ref={picker} className="visually-hidden" type="file" name="backup" accept=".gz,application/gzip"
          tabIndex={-1} aria-hidden="true"
          onChange={(event) => {
            const file = event.target.files?.[0];
            event.target.value = '';
            if (file) restore.mutate(file);
          }} />
      </div>
      {download.isSuccess ? (
        <p className="text-sm mt-2 break-words" role="status">
          Saved as {download.data}. It is in your Downloads folder, unless your browser asked you to choose another.
        </p>
      ) : null}
      {restore.isSuccess ? <ImportProgress /> : null}
    </div>
  );
}
