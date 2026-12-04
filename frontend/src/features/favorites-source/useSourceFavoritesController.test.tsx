// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useSourceFavoritesController, type SourceFavoritesControllerOutput } from './useSourceFavoritesController';

import type { DeviceProfile } from '@/api';
import { useSettingsUiStore } from '@/stores/settingsUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let ctl: SourceFavoritesControllerOutput;
const sent: { method: string; path: string; body: unknown }[] = [];

const settle = async () => {
  for (let i = 0; i < 5; i += 1) await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
};

/** Opens the controller over two sources, e621 shown and searched, and `credentialAnswer` for a save. */
const open = (credentialAnswer: () => Response) => {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = new URL(String(input), 'http://localhost').pathname.replace(/^\/api/, '');
      const method = init?.method ?? 'GET';
      if (method !== 'GET') sent.push({ method, path, body: init?.body ? JSON.parse(String(init.body)) : null });
      if (path === '/sources') {
        return Response.json({
          sources: [{ key: 'e621.net', label: 'e621' }, { key: 'pixiv', label: 'Pixiv' }],
          settings: { display: ['e621'], targets: ['e621'], displayInitialized: true },
          progress: { total: 2, matched: 1, failed: 0, pending: 1 }
        });
      }
      if (path === '/sources/settings') return Response.json({ settings: {}, progress: {} });
      if (path === '/credentials' && method === 'PUT') return credentialAnswer();
      if (path === '/credentials') return Response.json({ credentials: [{ provider: 'SAUCENAO', hasApiKey: true, username: null }] });
      if (path === '/favorites/sync/status') return Response.json({ status: 'idle', progress: null, results: [] });
      if (path.startsWith('/favorites/sync')) return Response.json({ status: 'idle', state: {} });
      return Response.json({ sites: [] });
    })
  );
  const user = { id: 'u', capabilities: {} } as unknown as DeviceProfile;
  function Harness() {
    ctl = useSourceFavoritesController({ authUser: user });
    return null;
  }
  root = createRoot(document.createElement('div'));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  act(() => root!.render(<QueryClientProvider client={client}><Harness /></QueryClientProvider>));
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  sent.length = 0;
  useSettingsUiStore.getState().resetSettingsUiState();
  vi.unstubAllGlobals();
});

it('saves the sources shown and searched as the reader turns them on and off', async () => {
  open(() => Response.json({}));
  await settle();
  const props = ctl.sourceSettingsProps;
  expect([...props.displaySet]).toEqual(['e621']);
  expect(props.sourceProgressSegments).toEqual({ matched: 50, failed: 0, pending: 50 });
  expect(props.saucenaoReady).toBe(true);

  act(() => props.toggleDisplaySource('pixiv'));
  act(() => props.toggleTargetSource('www.e621.net'));
  act(() => props.setAllDisplay(false));
  await settle();
  expect(sent.map((request) => request.body)).toEqual([
    { display: ['e621', 'pixiv'], targets: ['e621'], displayInitialized: true },
    { display: ['e621'], targets: [], displayInitialized: true },
    { display: [], targets: ['e621'], displayInitialized: true }
  ]);
});

it('clears the typed key once saved, and keeps the fields when the save fails', async () => {
  let fail = false;
  open(() => fail
    ? Response.json({ error: 'The key was refused.' }, { status: 400 })
    : Response.json({ credential: { provider: 'E621', username: 'ann', hasApiKey: true } }));
  await settle();
  act(() => ctl.sourceSettingsProps.updateCredentialInput('E621', 'username', ' ann '));
  act(() => ctl.sourceSettingsProps.updateCredentialInput('E621', 'apiKey', 'key'));
  await act(async () => ctl.sourceSettingsProps.saveCredential('E621'));
  expect(sent.at(-1)).toEqual({ method: 'PUT', path: '/credentials', body: { provider: 'E621', username: 'ann', apiKey: 'key' } });
  expect(useSettingsUiStore.getState().credentialInputs.E621).toEqual({ username: 'ann', apiKey: '' });
  expect(ctl.sourceSettingsProps.credentialsState).toEqual({ loading: false, error: null });

  fail = true;
  act(() => ctl.sourceSettingsProps.updateCredentialInput('E621', 'apiKey', 'bad'));
  await act(async () => ctl.sourceSettingsProps.saveCredential('E621'));
  expect(ctl.sourceSettingsProps.credentialsState.error).toBe('The key was refused.');
  expect(useSettingsUiStore.getState().credentialInputs.E621.apiKey).toBe('bad');

  // Nothing typed sends nothing.
  const before = sent.length;
  await act(async () => ctl.sourceSettingsProps.saveCredential('SAUCENAO'));
  expect(sent.length).toBe(before);
});

it('starts and cancels a favorites sync, searches every searchable source and logs out', async () => {
  open(() => Response.json({ credential: { provider: 'E621', username: null, hasApiKey: false } }));
  await settle();
  await act(async () => ctl.favoritesAccountsProps.runFavoritesSync(true));
  await act(async () => ctl.favoritesAccountsProps.cancelFavoritesSync());
  act(() => ctl.sourceSettingsProps.setAllTargets(true));
  act(() => ctl.sourceSettingsProps.toggleTargetSource('wd14'));
  await act(async () => ctl.sourceSettingsProps.logoutCredential('E621'));
  await settle();
  expect(sent).toEqual([
    { method: 'POST', path: '/favorites/sync', body: { deleteMissing: true } },
    { method: 'POST', path: '/favorites/sync/cancel', body: null },
    { method: 'PUT', path: '/sources/settings', body: { display: ['e621'], targets: ['e621', 'pixiv'], displayInitialized: true } },
    { method: 'PUT', path: '/credentials', body: { provider: 'E621', username: '', apiKey: '' } }
  ]);
  expect(ctl.favoritesAccountsProps.favoritesSyncState).toEqual({ loading: false, error: null });
  expect(useSettingsUiStore.getState().credentialLastProvider).toBe('E621');
});
