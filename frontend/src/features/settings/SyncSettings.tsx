import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronRight, Cloud, FolderSync } from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import type { ReactNode } from 'react';

import { BackupFile, OldServerImport } from './BackupSettings';
import { OriginalsSettings } from './OriginalsSettings';

import { api } from '@/api';
import type { SyncSettings as Saved, SyncStatus } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { queryKeys } from '@/lib/query-keys';
import { useErrorToast } from '@/lib/useErrorToast';


const SETTINGS_KEY = ['sync', 'settings'] as const;
const STATUS_KEY = ['sync', 'status'] as const;
const GOOGLE_KEY = ['sync', 'google'] as const;
const SHARED = 'Every device you connect to the same folder shares tags, stars, favorites, read marks, sources and settings. Booru passwords and keys stay on each device; grid columns and automatic tagging are set per device. Pictures and videos go to the folder only if you sync them below; a file that stays on this device keeps its tags and stars here too, unless it is a booru favorite.';
const inputClass = 'form-control form-control-sm bg-background text-foreground border-secondary';
const when = (iso: string) =>
  new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(iso));

function ConnectForm({ saved, mayReplaceFolder, onDone, onCancel }: {
  saved: Saved; mayReplaceFolder: () => Promise<boolean>; onDone: () => void; onCancel: () => void;
}) {
  const client = useQueryClient();
  const [url, setUrl] = useState(saved.url ?? '');
  const [username, setUsername] = useState(saved.username ?? '');
  const [password, setPassword] = useState('');
  const ids = { url: useId(), username: useId(), password: useId() };
  const connect = useMutation({
    mutationFn: () => api.connectSync({ url, username, ...(password || !saved.hasPassword ? { password } : {}) }),
    onSuccess: (value) => {
      client.setQueryData(SETTINGS_KEY, value);
      void client.invalidateQueries({ queryKey: STATUS_KEY });
      void client.invalidateQueries({ queryKey: queryKeys.originals });
      onDone();
    }
  });
  useErrorToast(connect.error);

  return (
    <form
      className="grid gap-3 mt-3 sm:grid-cols-2"
      onSubmit={(event) => {
        event.preventDefault();
        const same = saved.url === url && saved.username === username;
        void (same ? Promise.resolve(true) : mayReplaceFolder()).then((yes) => { if (yes) connect.mutate(); });
      }}
    >
      <div className="sm:col-span-2">
        <label className="form-label text-sm mb-1 text-muted-foreground" htmlFor={ids.url}>Folder address</label>
        <input id={ids.url} name="url" type="url" required inputMode="url" autoComplete="url" className={inputClass}
          placeholder="https://cloud.example.org/remote.php/dav/files/you/GoonCave" value={url}
          onChange={(event) => setUrl(event.target.value)} />
      </div>
      <div>
        <label className="form-label text-sm mb-1 text-muted-foreground" htmlFor={ids.username}>User name</label>
        <input id={ids.username} name="username" type="text" autoComplete="username" className={inputClass}
          value={username} onChange={(event) => setUsername(event.target.value)} />
      </div>
      <div>
        <label className="form-label text-sm mb-1 text-muted-foreground" htmlFor={ids.password}>
          Password{saved.hasPassword ? ' · saved' : ''}
        </label>
        <input id={ids.password} name="password" type="password" autoComplete="current-password" className={inputClass}
          placeholder={saved.hasPassword ? 'Empty keeps it on the same server' : ''} value={password}
          onChange={(event) => setPassword(event.target.value)} />
      </div>
      <div className="sm:col-span-2 flex flex-wrap items-center gap-2">
        <button className="btn btn-outline-light btn-sm" type="submit" disabled={connect.isPending || !url.trim()}>
          {connect.isPending ? 'Checking the folder…' : saved.url ? 'Save and sync' : 'Connect folder'}
        </button>
        <button className="btn btn-link btn-sm" type="button" onClick={onCancel}>Cancel</button>
      </div>
    </form>
  );
}

function Section({ id, title, children }: { id: string; title: string; children: ReactNode }) {
  return (
    <section className="settings-section" aria-labelledby={id}>
      <h2 className="h5 mb-3" id={id}>{title}</h2>
      <div className="list-group list-group-segmented">{children}</div>
    </section>
  );
}

export function SyncSettings() {
  return (
    <div className="col-12">
      <Section id="sync-devices-heading" title="Sync between devices"><DeviceSync /></Section>
      <Section id="originals-heading" title="Pictures and videos"><OriginalsSettings /></Section>
      <Section id="backup-file-heading" title="Backup file"><BackupFile /></Section>
      <Section id="old-server-heading" title="Move from an old GoonCave server"><OldServerImport /></Section>
    </div>
  );
}

type Choice = 'choose' | 'webdav';

const RELEASES = 'https://github.com/LiukScot/gooncave/releases/latest';

const syncedAt = (iso: string) => {
  const date = new Date(iso);
  return date.toDateString() === new Date().toDateString()
    ? `today, ${new Intl.DateTimeFormat(undefined, { timeStyle: 'short' }).format(date)}`
    : when(iso);
};

function statusLine(status: SyncStatus | undefined): string {
  if (status?.state === 'syncing') return 'Syncing with the folder…';
  if (status?.state === 'error') return 'The last sync did not finish. GoonCave tries again every minute.';
  return status?.lastSyncAt ? `Synced ${syncedAt(status.lastSyncAt)}` : 'Waiting for the first sync.';
}

function TargetRow({ icon: Icon, name, hint, disabled, onClick }: {
  icon: LucideIcon; name: string; hint: string; disabled?: boolean; onClick: () => void;
}) {
  return (
    <button className="list-group-item flex w-full items-center gap-3 text-left text-foreground" type="button"
      disabled={disabled} onClick={onClick}>
      <Icon className="size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <span className="flex-1 min-w-0">
        <span className="block font-medium">{name}</span>
        <span className="block text-muted-foreground text-xs">{hint}</span>
      </span>
      <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
    </button>
  );
}

/** Follows the Google sign-in the core runs, also one started before this page opened. */
function useGoogleSignIn(onConnected: () => void) {
  const client = useQueryClient();
  const signIn = useQuery({
    queryKey: GOOGLE_KEY,
    queryFn: api.getGoogleSignIn,
    refetchInterval: (query) => (query.state.data?.waiting ? 1000 : false)
  });
  const start = useMutation({
    mutationFn: api.startGoogleSignIn,
    onSuccess: ({ open }) => {
      client.setQueryData(GOOGLE_KEY, { waiting: true, error: null });
      if (open) window.open(open, '_blank', 'noopener');
    }
  });
  const cancel = useMutation({
    mutationFn: api.cancelGoogleSignIn,
    onSuccess: (value) => client.setQueryData(GOOGLE_KEY, value)
  });
  const waiting = signIn.data?.waiting ?? false;
  const failed = signIn.data?.error ?? null;
  const [error, setError] = useState<string | null>(null);
  const wasWaiting = useRef(false);
  useEffect(() => {
    if (wasWaiting.current && !waiting) {
      setError(failed);
      void client.invalidateQueries({ queryKey: SETTINGS_KEY });
      void client.invalidateQueries({ queryKey: STATUS_KEY });
      void client.invalidateQueries({ queryKey: queryKeys.originals });
      if (!failed && !cancel.isSuccess) onConnected();
    }
    if (waiting) setError(null);
    wasWaiting.current = waiting;
  }, [waiting, failed, client, cancel.isSuccess, onConnected]);
  useErrorToast(error);
  useErrorToast(start.error ?? cancel.error);
  return {
    waiting,
    page: start.data?.open ?? null,
    busy: start.isPending,
    start: () => {
      cancel.reset();
      start.mutate();
    },
    cancel: () => cancel.mutate()
  };
}

function DeviceSync() {
  const client = useQueryClient();
  const confirm = useConfirm();
  const settings = useQuery({ queryKey: SETTINGS_KEY, queryFn: api.getSyncSettings });
  const connected = Boolean(settings.data?.url ?? settings.data?.googleAccount);
  const status = useQuery({
    queryKey: STATUS_KEY,
    queryFn: api.getSyncStatus,
    enabled: connected,
    refetchInterval: (query) => (query.state.data?.state === 'syncing' ? 1000 : 5000)
  });
  // What replaces the connected folder while the person changes it.
  const [choice, setChoice] = useState<Choice | null>(null);
  const showFolder = useCallback(() => setChoice(null), []);
  const google = useGoogleSignIn(showFolder);
  const syncNow = useMutation({
    mutationFn: api.syncNow,
    onSuccess: () => void client.invalidateQueries({ queryKey: STATUS_KEY })
  });
  const disconnect = useMutation({
    mutationFn: api.disconnectSync,
    onSuccess: (value) => {
      client.setQueryData(SETTINGS_KEY, value);
      client.removeQueries({ queryKey: STATUS_KEY });
      void client.invalidateQueries({ queryKey: queryKeys.originals });
    }
  });
  useErrorToast(status.data?.error, undefined, { onlyOnline: true });
  useErrorToast(status.isError ? `Sync status could not be read: ${status.error.message}` : null);
  useErrorToast(syncNow.error ?? disconnect.error);

  if (settings.isPending) {
    return <p className="list-group-item text-muted-foreground text-sm" role="status">Looking for your sync folder…</p>;
  }
  if (settings.isError) {
    return (
      <div className="list-group-item">
        <p className="text-sm">Sync settings could not be loaded: {settings.error.message}</p>
        <button className="btn btn-outline-light btn-sm mt-2" type="button" disabled={settings.isFetching}
          onClick={() => void settings.refetch()}>Load sync settings again</button>
      </div>
    );
  }

  const saved = settings.data;
  const value = status.data;

  const mayReplaceFolder = async () => {
    const count = saved.onlyInFolder;
    if (count === 0) return true;
    return confirm(
      `${count === 1 ? '1 file is' : `${count} files are`} only in the folder you ${connected ? 'use now' : 'used last'}. If you connect another folder, ${count === 1 ? 'it leaves' : 'they leave'} the Gallery. To keep ${count === 1 ? 'it' : 'them'}, turn on Keep every file on this device first and wait for the download.`,
      { title: 'Connect another folder?', confirmLabel: 'Connect it' }
    );
  };

  if (google.waiting) {
    return (
      <div className="list-group-item">
        <p className="font-medium" role="status">Waiting for your Google sign-in</p>
        <p className="text-muted-foreground text-xs mt-1">
          {google.page ? 'Finish the sign-in in your browser, then come back here.' : 'Finish the sign-in on Google\'s page.'}
          {connected ? ' Your current folder stays connected until then.' : ''}
        </p>
        <div className="mt-3 flex flex-wrap items-center gap-2">
          {google.page ? (
            <a className="btn btn-outline-light btn-sm" href={google.page} target="_blank" rel="noreferrer">Open the page again</a>
          ) : null}
          <button className="btn btn-link btn-sm" type="button" onClick={google.cancel}>Cancel</button>
        </div>
      </div>
    );
  }

  if (choice === 'webdav') {
    return (
      <section className="list-group-item" aria-labelledby="sync-webdav-heading">
        <h3 className="font-medium" id="sync-webdav-heading">WebDAV folder</h3>
        <ConnectForm saved={saved} mayReplaceFolder={mayReplaceFolder} onDone={showFolder}
          onCancel={() => setChoice('choose')} />
      </section>
    );
  }

  if (!connected || choice === 'choose') {
    return (
      <>
        <div className="list-group-item">
          <p className="text-sm">Choose where your devices meet. You can change it later.</p>
          <p className="text-muted-foreground text-xs mt-1">{SHARED}</p>
        </div>
        {saved.googleAvailable ? (
          <TargetRow icon={Cloud} name="Google Drive" hint="Sign in with your Google account" disabled={google.busy}
            onClick={() => void mayReplaceFolder().then((yes) => { if (yes) google.start(); })} />
        ) : (
          <div className="list-group-item flex flex-wrap items-center gap-3">
            <Cloud className="size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
            <span className="flex-1 min-w-0">
              <span className="block font-medium">Google Drive</span>
              <span className="block text-muted-foreground text-xs">This build of GoonCave cannot sign in to Google. The released app can.</span>
            </span>
            <a className="btn btn-outline-light btn-sm" href={RELEASES} target="_blank" rel="noreferrer">Get the released app</a>
          </div>
        )}
        <TargetRow icon={FolderSync} name="WebDAV folder" hint="Nextcloud or your own server"
          onClick={() => setChoice('webdav')} />
        {connected ? (
          <div className="list-group-item">
            <button className="btn btn-link btn-sm" type="button" onClick={showFolder}>Keep the current folder</button>
          </div>
        ) : null}
      </>
    );
  }

  const Icon = saved.googleAccount ? Cloud : FolderSync;
  return (
    <section className="list-group-item" aria-labelledby="sync-folder-heading">
      <div className="flex items-start gap-3">
        <Icon className="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <div className="flex-1 min-w-0">
          <h3 className="font-medium" id="sync-folder-heading">{saved.googleAccount ? 'Google Drive' : 'WebDAV folder'}</h3>
          <p className="text-sm break-all">
            {saved.googleAccount ?? saved.url}
            {saved.username ? <span className="text-muted-foreground"> · {saved.username}</span> : null}
          </p>
          <p className="text-muted-foreground text-xs mt-1" role="status" aria-live="polite">{statusLine(value)}</p>
        </div>
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button className="btn btn-outline-light btn-sm" type="button"
          disabled={syncNow.isPending || value?.state === 'syncing'} onClick={() => syncNow.mutate()}>
          {value?.state === 'error' ? 'Try again now' : 'Sync now'}
        </button>
        <button className="btn btn-outline-light btn-sm" type="button" onClick={() => setChoice('choose')}>Change</button>
        <button className="btn btn-outline-danger btn-sm" type="button" disabled={disconnect.isPending}
          onClick={() => disconnect.mutate()}>Disconnect</button>
      </div>
      <p className="text-muted-foreground text-xs mt-3">
        {SHARED} Changes upload a few seconds after you make them. One backup a day goes to the folder's
        GoonCave/backups, and the last 14 are kept.
      </p>
    </section>
  );
}
