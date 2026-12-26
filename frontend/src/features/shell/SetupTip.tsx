import { useQuery, type QueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { Copy, EyeOff, FolderSync, ScanSearch, Sparkles, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { create } from 'zustand';

import { api } from '@/api';
import { useUpdateNoticeStore } from '@/features/app-update/updateNoticeStore';
import { useAppUpdate } from '@/hooks/appUpdate';
import { useSources } from '@/hooks/sources';
import { queryKeys } from '@/lib/query-keys';

const tips = {
  blacklist: {
    title: 'Hide unwanted tags', icon: EyeOff, to: '/app/settings/blacklist',
    text: 'Choose which tags to hide in Explore, Subscriptions and Library.', action: 'Edit blacklist'
  },
  sources: {
    title: 'Find the original posts', icon: ScanSearch, to: '/app/settings/file-sources',
    text: 'Automatically find where your pictures were posted and import their tags.', action: 'Set up file sources'
  },
  matching: {
    title: 'Matching images', icon: Copy, to: '/app/settings/duplicates',
    text: 'Find copies across your sites and choose which favorites to keep.', action: 'Choose how to handle copies'
  },
  backup: {
    title: 'Back up your library', icon: FolderSync, to: '/app/settings/sync',
    text: 'Save a backup or share your library with your other devices.', action: 'Backup & sync'
  },
  extra: {
    title: 'Extra', icon: Sparkles, to: '/app/settings/extra',
    text: 'Explore Settings → Extra for more ways to customize GoonCave.', action: 'Open Extra'
  }
} as const;

type Tip = keyof typeof tips;
const key = (name: string) => 'gooncave:setup:' + name;
const DAY_MS = 24 * 60 * 60 * 1000;

function read(name: string) {
  try {
    return window.localStorage.getItem(key(name));
  } catch (error) {
    console.warn('Could not read setup preferences', error);
    return null;
  }
}

function save(name: string, value: string) {
  try {
    window.localStorage.setItem(key(name), value);
  } catch (error) {
    console.warn('Setup preferences will last only for this session', error);
  }
}

const useTips = create<{
  closed: ReadonlySet<string>;
  imported: boolean;
  close: (tip: Tip) => void;
}>(() => ({
  closed: new Set(Object.keys(tips).filter((name) => read(name) === 'closed')),
  imported: false,
  close: (tip) => {
    const { closed } = useTips.getState();
    if (closed.has(tip)) return;
    save(tip, 'closed');
    useTips.setState({ closed: new Set(closed).add(tip) });
  }
}));

export function noteFileImport(client: QueryClient) {
  void client.invalidateQueries({ queryKey: queryKeys.sources.list() });
  useTips.setState({ imported: true });
}

export function SetupTip({ name }: { name: Tip }) {
  const hidden = useTips((state) => state.closed.has(name));
  const close = useTips((state) => state.close);
  if (hidden) return null;
  const { title, icon: Icon, text, action, to } = tips[name];
  return (
    <section className={`update-card setup-tip${name === 'extra' ? ' extra-tip' : ''}`} aria-label={title}>
      <div className="update-card-head">
        <strong><Icon size={18} aria-hidden="true" />{title}</strong>
        <button type="button" aria-label={`Dismiss ${title}`} onClick={() => close(name)}><X aria-hidden="true" /></button>
      </div>
      <span className="text-muted-foreground">{text}</span>
      <Link to={to} className="btn btn-primary btn-sm" onClick={() => close(name)}>{action}</Link>
    </section>
  );
}

export function ExtraTip({ pathname }: { pathname: string }) {
  const update = useAppUpdate();
  const closedVersion = useUpdateNoticeStore((state) => state.closedVersion);
  const closed = useTips((state) => state.closed.has('extra'));
  const [ready, setReady] = useState(false);
  const inExtra = pathname.replace(/\/$/, '') === tips.extra.to;
  useEffect(() => {
    if (closed) return;
    if (inExtra) {
      useTips.getState().close('extra');
      return;
    }
    const now = Date.now();
    const saved = Number(read('first-launch'));
    const started = Number.isSafeInteger(saved) && saved > 0 && saved <= now ? saved : now;
    if (started !== saved) save('first-launch', String(started));
    const remaining = started + DAY_MS - now;
    if (remaining <= 0) setReady(true);
    else {
      const timer = window.setTimeout(() => setReady(true), remaining);
      return () => window.clearTimeout(timer);
    }
  }, [closed, inExtra]);
  if (!ready || closed || inExtra || update.isPending || (update.data?.newer && update.data.latest !== closedVersion)) return null;
  return <SetupTip name="extra" />;
}

export function FileSourcesTip() {
  const wanted = useTips((state) => state.imported && !state.closed.has('sources'));
  const sources = useSources({ enabled: wanted, onlyIfMissing: true });
  return wanted && sources.isSuccess && !sources.data.settings.automatic ? <SetupTip name="sources" /> : null;
}

export function BackupTip() {
  const closed = useTips((state) => state.closed.has('backup'));
  const settings = useQuery({ queryKey: queryKeys.syncSettings, queryFn: api.getSyncSettings, enabled: !closed });
  if (!settings.isSuccess || settings.data.url || settings.data.googleAccount) return null;
  return <SetupTip name="backup" />;
}
