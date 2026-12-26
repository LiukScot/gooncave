// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { BackupTip, ExtraTip, FileSourcesTip, noteFileImport, SetupTip } from './SetupTip';

import { api } from '@/api';
import { queryKeys } from '@/lib/query-keys';

const update = vi.hoisted(() => ({ newer: false, latest: 'v3' }));
vi.mock('@/hooks/appUpdate', () => ({ useAppUpdate: () => ({ data: update }) }));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ to, children, onClick }: { to: string; children: ReactNode; onClick: () => void }) =>
    <a href={to} onClick={(event) => { event.preventDefault(); onClick(); }}>{children}</a>
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const host = document.createElement('div');
let root: ReturnType<typeof createRoot>;
function render(child: ReactNode, client = new QueryClient()) {
  root = createRoot(host);
  const show = (content: ReactNode) => act(() => root.render(<QueryClientProvider client={client}>{content}</QueryClientProvider>));
  show(child);
  return show;
}

afterEach(() => {
  act(() => root.unmount());
  vi.useRealTimers();
  update.newer = false;
});

it('still dismisses a hint for the session when the device blocks storage', async () => {
  const blocked = () => { throw new Error('Storage disabled'); };
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  const read = vi.spyOn(window.localStorage, 'getItem').mockImplementation(blocked);
  const write = vi.spyOn(window.localStorage, 'setItem').mockImplementation(blocked);
  try {
    vi.resetModules();
    const { SetupTip: FreshTip } = await import('./SetupTip');
    render(<FreshTip name="backup" />);
    act(() => host.querySelector('button')!.click());
    expect(host.querySelector('a')).toBeNull();
    expect(warn).toHaveBeenCalledWith(expect.stringContaining('only for this session'), expect.any(Error));
  } finally {
    read.mockRestore();
    write.mockRestore();
    warn.mockRestore();
  }
});

it('waits a day, gives updates priority and remembers a direct visit to Extra', () => {
  vi.useFakeTimers();
  const menu = <ExtraTip pathname="/app/gallery" />;
  const show = render(menu);
  act(() => vi.advanceTimersByTime(86_400_000 - 1));
  expect(host.querySelector('a')).toBeNull();
  update.newer = true;
  act(() => vi.advanceTimersByTime(1));
  expect(host.querySelector('a')).toBeNull();
  update.newer = false;
  show(<ExtraTip pathname="/app/settings" />);
  expect(host.querySelector('a')?.getAttribute('href')).toBe('/app/settings/extra');
  show(<ExtraTip pathname="/app/settings/extra/" />);
  show(menu);
  expect(host.querySelector('a')).toBeNull();
  expect(localStorage.getItem('gooncave:setup:extra')).toBe('closed');
});

it('dismisses only the chosen tip on the device', () => {
  render(<><SetupTip name="blacklist" /><SetupTip name="matching" /></>);
  act(() => host.querySelector('button')!.click());
  expect(host.querySelectorAll('a')).toHaveLength(1);
  expect(host.querySelector('a')?.getAttribute('href')).toBe('/app/settings/duplicates');
  expect(localStorage.getItem('gooncave:setup:blacklist')).toBe('closed');
});

it('offers sources only after an import and only with automatic search off', async () => {
  const fetchSources = vi.spyOn(api, 'getSources').mockRejectedValue(new Error('Unexpected counts request'));
  const client = new QueryClient();
  client.setQueryData(queryKeys.sources.list(), { settings: { automatic: true } });
  render(<FileSourcesTip />, client);
  expect(host.querySelector('a')).toBeNull();
  act(() => noteFileImport(client));
  expect(client.getQueryState(queryKeys.sources.list())?.isInvalidated).toBe(true);
  expect(fetchSources).not.toHaveBeenCalled();
  fetchSources.mockRestore();
  expect(host.querySelector('a')).toBeNull();
  await act(async () => {
    client.setQueryData(queryKeys.sources.list(), { settings: { automatic: false } });
    await vi.waitFor(() => expect(host.querySelector('a')).not.toBeNull());
  });
  expect(host.querySelector('a')?.getAttribute('href')).toBe('/app/settings/file-sources');
  act(() => host.querySelector('a')!.click());
  expect(host.querySelector('a')).toBeNull();
});

it.each([{}, { url: 'https://example.test' }, { googleAccount: 'example' }])('only suggests backup without a synced folder %o', (saved) => {
  const client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity } } });
  client.setQueryData(queryKeys.syncSettings, saved);
  render(<BackupTip />, client);
  expect(Boolean(host.querySelector('a'))).toBe(Object.keys(saved).length === 0);
});
