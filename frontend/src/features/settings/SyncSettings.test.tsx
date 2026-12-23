// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { SyncSettings } from './SyncSettings';

const confirm = vi.hoisted(() => vi.fn());
const toastError = vi.hoisted(() => vi.fn());
vi.mock('@/components/confirm-dialog', () => ({ useConfirm: () => confirm }));
vi.mock('sonner', () => ({ toast: { error: toastError } }));
vi.mock('./OriginalsSettings', () => ({ OriginalsSettings: () => null }));
vi.mock('./BackupSettings', () => ({ BackupFile: () => null, OldServerImport: () => null }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const none = {
  url: null as string | null, username: null as string | null, hasPassword: false,
  googleAccount: null as string | null, googleAvailable: true, onlyInFolder: 0
};
const webdav = { ...none, url: 'https://cloud.example.org/dav', username: 'ann', hasPassword: true };

/** The core's answers, as its routes give them. */
let core: { settings: typeof none; google: { waiting: boolean; error: string | null }; page: string | null };
let requests: string[];
let root: ReturnType<typeof createRoot> | null = null;
let host: HTMLElement;

beforeEach(() => {
  core = { settings: none, google: { waiting: false, error: null }, page: 'https://accounts.google.com/x' };
  requests = [];
  confirm.mockResolvedValue(true);
  vi.stubGlobal('open', vi.fn());
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = new URL(String(input), 'http://localhost').pathname.replace(/^.*\/sync\//, '');
    const method = init?.method ?? 'GET';
    if (method !== 'GET') requests.push(`${method} ${path}`);
    if (path === 'google' && method === 'POST') {
      core.google = { waiting: true, error: null };
      return Response.json({ open: core.page });
    }
    if (path === 'google' && method === 'DELETE') core.google = { waiting: false, error: null };
    if (path === 'google') return Response.json(core.google);
    if (path === 'status') {
      return Response.json({ state: 'idle', lastSyncAt: new Date().toISOString(), error: null });
    }
    if (method === 'PUT') core.settings = webdav;
    if (method === 'DELETE') core.settings = none;
    return Response.json(core.settings);
  }));
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

const shows = (text: string) =>
  vi.waitFor(async () => {
    await act(async () => undefined);
    expect(host.textContent).toContain(text);
  }, 3000);

const press = async (name: string) => {
  const button = [...host.querySelectorAll('button')].find((item) => item.textContent?.startsWith(name));
  if (!button) throw new Error(`No button ${name} in ${host.textContent}`);
  await act(async () => button.click());
};

const render = async (settings: typeof none, text: string) => {
  core.settings = settings;
  host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><SyncSettings /></QueryClientProvider>));
  await shows(text);
};

it('connects Google Drive in place of WebDAV once the person signed in', async () => {
  await render(webdav, 'https://cloud.example.org/dav');
  await press('Change');
  await press('Google Drive');
  await shows('Waiting for your Google sign-in');
  expect(host.textContent).toContain('Your current folder stays connected until then.');
  expect(window.open).toHaveBeenCalledWith('https://accounts.google.com/x', '_blank', 'noopener');

  core.settings = { ...none, googleAccount: 'ann@example.com' };
  core.google = { waiting: false, error: null };
  await shows('ann@example.com');
  expect(host.textContent).toContain('Synced today');
  expect(host.textContent).not.toContain('WebDAV');
});

it('goes back to the choice with the connected folder kept when the sign-in is cancelled', async () => {
  await render(webdav, 'https://cloud.example.org/dav');
  await press('Change');
  await press('Google Drive');
  await shows('Waiting for your Google sign-in');
  await press('Cancel');
  await shows('Choose where your devices meet');
  await press('Keep the current folder');
  await shows('https://cloud.example.org/dav');
  expect(requests).toEqual(['POST google', 'DELETE google']);
});

it('says why a sign-in failed, and lets the system show the page on the iPhone', async () => {
  core.page = null;
  await render(none, 'Choose where your devices meet');
  await press('Google Drive');
  await shows('Waiting for your Google sign-in');
  expect(window.open).not.toHaveBeenCalled();
  expect(host.textContent).not.toContain('Open the page again');
  core.google = { waiting: false, error: 'GoonCave did not get access.' };
  await shows('Choose where your devices meet');
  expect(toastError).toHaveBeenCalledWith('GoonCave did not get access.', undefined);
});

it('asks before another folder replaces the only place some files are in', async () => {
  confirm.mockResolvedValue(false);
  await render({ ...webdav, onlyInFolder: 3 }, 'https://cloud.example.org/dav');
  await press('Change');
  await press('Google Drive');
  expect(confirm.mock.calls[0]?.[0]).toContain('3 files are only in the folder you use now');
  expect(requests).toEqual([]);

  // Saving the same WebDAV folder, as with a new password, moves nothing.
  await press('WebDAV folder');
  await act(async () => host.querySelector('form')?.requestSubmit());
  await shows('Synced today');
  expect(confirm).toHaveBeenCalledTimes(1);
  expect(requests).toEqual(['PUT settings']);
});

it('disconnects back to the choice', async () => {
  await render({ ...none, googleAccount: 'ann@example.com' }, 'ann@example.com');
  await press('Disconnect');
  await shows('Choose where your devices meet');
});

it('explains a build without Google and still offers WebDAV', async () => {
  await render({ ...none, googleAvailable: false }, 'cannot sign in to Google');
  await press('WebDAV folder');
  await shows('Folder address');
  await press('Cancel');
  await shows('Choose where your devices meet');
});
