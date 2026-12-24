// @vitest-environment happy-dom

import { notifyManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { toast } from 'sonner';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { UpdateCard } from './UpdateCard';
import { UpdateDialog } from './UpdateDialog';
import { useUpdateNoticeStore } from './updateNoticeStore';

import type { AppUpdate, UpdateInstall } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
notifyManager.setScheduler((notify) => notify());

const NEWER: AppUpdate = {
  current: '2.11.1',
  latest: 'v2.12.0',
  newer: true,
  notes: '**New**\n- Sync through Google Drive\n- Smaller `sync` files\n\n**Fixed**\n- A bug',
  installs: true,
  url: 'https://github.com/lu-scot/gooncave/releases'
};

let root: ReturnType<typeof createRoot> | null = null;
/** What the core answers, and the requests it got. */
let core: { update: AppUpdate; install: UpdateInstall; afterStart: UpdateInstall };
let requests: string[];

beforeEach(() => {
  core = { update: NEWER, install: { state: 'idle' }, afterStart: { state: 'installing', percent: 40 } };
  requests = [];
  vi.stubGlobal('fetch', vi.fn(async (input: string, init?: RequestInit) => {
    const path = new URL(input, 'http://core').pathname;
    const method = init?.method ?? 'GET';
    requests.push(`${method} ${path}`);
    if (method === 'POST' && path.endsWith('/update/install')) core.install = core.afterStart;
    const body = path.endsWith('/update/restart') ? { restarting: true } : path.endsWith('/update/install') ? core.install : core.update;
    return new Response(JSON.stringify(body), { headers: { 'Content-Type': 'application/json' } });
  }));
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  localStorage.clear();
  useUpdateNoticeStore.setState({ closedVersion: null, notesOpen: false });
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const mount = async () => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={new QueryClient()}>
        <UpdateCard place="menu" />
        <UpdateDialog />
      </QueryClientProvider>
    );
  });
};

const control = (name: string) =>
  [...document.querySelectorAll<HTMLElement>('button, a')].find(
    (element) => (element.getAttribute('aria-label') ?? element.textContent) === name
  );
const click = async (name: string) => {
  const element = control(name);
  if (!element) throw new Error(`No control named ${name} in: ${document.body.textContent}`);
  await act(async () => element.click());
};

it('says a newer version is out and shows its notes as a list', async () => {
  await mount();
  expect(document.body.textContent).toContain('2.12.0 is out');
  await click("What's new");
  expect([...document.querySelectorAll('.release-notes li')].map((item) => item.textContent?.trim())).toEqual([
    'Sync through Google Drive', 'Smaller sync files', 'A bug'
  ]);
});

it('stays quiet when this is the latest version', async () => {
  core.update = { ...NEWER, current: '2.12.0', newer: false };
  await mount();
  expect(document.body.textContent).toBe('');
});

it('stays quiet when GitHub could not be reached', async () => {
  core.update = { ...NEWER, latest: null, newer: false, notes: '' };
  await mount();
  expect(document.body.textContent).toBe('');
});

it('stays closed for that version and returns for the next one', async () => {
  await mount();
  await click('Close the notice about 2.12.0');
  expect(document.body.textContent).toBe('');
  expect(localStorage.getItem('gooncave:update-notice-closed')).toBe('v2.12.0');

  act(() => root?.unmount());
  core.update = { ...NEWER, latest: 'v2.12.1' };
  await mount();
  expect(document.body.textContent).toContain('2.12.1 is out');
});

it('opens the releases page where the app cannot install by itself', async () => {
  core.update = { ...NEWER, installs: false };
  await mount();
  await click("What's new");
  expect(control('Open releases')?.getAttribute('href')).toBe(NEWER.url);
  expect(control('Update')).toBeUndefined();
  expect(requests).not.toContain('GET /api/update/install');
});

it('shows how far the install has got, then restarts into it', async () => {
  await mount();
  await click("What's new");
  await click('Update');
  expect(document.body.textContent).toContain('Updating: 40%');

  core.install = { state: 'ready' };
  await act(async () => {
    await vi.waitFor(() => expect(requests.at(-1)).toBe('GET /api/update/install'), { timeout: 3000 });
  });
  await click('Restart');
  expect(requests.at(-1)).toBe('POST /api/update/restart');
});

it('offers another try and the releases page when the install fails', async () => {
  core.afterStart = { state: 'failed' };
  await mount();
  await click("What's new");
  await click('Update');
  expect(document.body.textContent).toContain('The update did not install.');
  expect(control('Open releases')?.getAttribute('href')).toBe(NEWER.url);

  core.afterStart = { state: 'notReadyYet' };
  await click('Try again');
  expect(document.body.textContent).toContain('The Linux package is not out yet.');
});

it('keeps the notice after Not now, and says so when the core refuses to start', async () => {
  const refused = vi.spyOn(toast, 'error').mockReturnValue('');
  await mount();
  await click("What's new");
  await click('Not now');
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(document.body.textContent).toContain('2.12.0 is out');

  await click("What's new");
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ error: 'No updates here.' }), { status: 501 })));
  await click('Update');
  expect(refused).toHaveBeenCalledWith('No updates here.');
  refused.mockRestore();
});

it('keeps a dismissed notice hidden in memory if storage is blocked', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  vi.spyOn(localStorage, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
  await mount();
  await click('Close the notice about 2.12.0');
  expect(warn).toHaveBeenCalledWith(expect.stringContaining('Could not save'), expect.any(Error));
  expect(document.body.textContent).toBe('');
});

it('allows another restart after the core refuses one', async () => {
  core.install = { state: 'ready' };
  const refused = vi.spyOn(toast, 'error').mockReturnValue('');
  await mount();
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ error: 'Restart failed.' }), { status: 500 })));
  await click('Restart');
  expect(refused).toHaveBeenCalledWith('Restart failed.');
  expect(control('Restart')).toHaveProperty('disabled', false);
});

it('shows the notice even when reading the dismissed version is blocked', async () => {
  vi.resetModules();
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  vi.spyOn(localStorage, 'getItem').mockImplementation(() => { throw new Error('blocked'); });
  const { useUpdateNoticeStore: store } = await import('./updateNoticeStore');
  expect(store.getState().closedVersion).toBeNull();
  expect(warn).toHaveBeenCalledWith(expect.stringContaining('Could not read'), expect.any(Error));
});
