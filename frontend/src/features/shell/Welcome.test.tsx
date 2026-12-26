// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { Welcome } from './Welcome';

import { installAppLock, useAppLockStore } from '@/features/app-lock/appLock';
import { StatisticsSetting } from '@/features/settings/ExtraSettings';
import { queryKeys } from '@/lib/query-keys';

const navigate = vi.hoisted(() => vi.fn());
vi.mock('@tanstack/react-router', async importOriginal => ({
  ...await importOriginal<typeof import('@tanstack/react-router')>(),
  useNavigate: () => navigate
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const host = document.createElement('div');
document.body.append(host);
let root: ReturnType<typeof createRoot>;
const client = new QueryClient();
function render(statistics: boolean | null = null) {
  client.setQueryData(queryKeys.device, { statistics });
  root = createRoot(host);
  act(() => root.render(<QueryClientProvider client={client}><Welcome><StatisticsSetting /></Welcome></QueryClientProvider>));
}
function toggleStatistics() {
  act(() => host.querySelector<HTMLInputElement>('[role="switch"]')!.click());
}
function click(label: string) {
  const button = Array.from(host.querySelectorAll('button')).find(b => b.textContent === label);
  if (!button) throw new Error(label);
  act(() => button.click());
}
afterEach(() => {
  act(() => root.unmount());
  navigate.mockReset();
  vi.unstubAllGlobals();
  localStorage.clear();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
});

it('requires a choice and persists only the final answer in the core', async () => {
  const fetch = vi.fn(async () => Response.json(false));
  vi.stubGlobal('fetch', fetch);
  render();
  click('Explore GoonCave');
  expect(host.querySelector('[role=alert]')).toBeTruthy();
  click('Allow statistics');
  expect(fetch).not.toHaveBeenCalled();
  click('No thanks');
  await act(async () => click('Connect an account'));
  expect(fetch).toHaveBeenCalledWith(expect.stringMatching(/\/activity$/), expect.objectContaining({ method: 'PUT', body: 'false' }));
  expect(navigate).toHaveBeenCalledWith(expect.objectContaining({ to: '/app/settings/accounts' }));
  expect(client.getQueryData(queryKeys.device)).toMatchObject({ statistics: false });
});

it('keeps the choice open if the core cannot persist it', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => Response.json({}, { status: 500 })));
  render();
  click('Allow statistics');
  await act(async () => click('Explore GoonCave'));
  expect(host.querySelector('[role=alert]')).toBeTruthy();
  expect(navigate).not.toHaveBeenCalled();
});

it('stops reporting after the core confirms withdrawal', async () => {
  vi.stubEnv('DEV', false);
  vi.spyOn(navigator, 'webdriver', 'get').mockReturnValue(false);
  const fetch = vi.fn(async (_url: string, init: RequestInit) => Response.json(init.method === 'PUT' ? false : 'sent'));
  vi.stubGlobal('fetch', fetch);
  render(true);
  await act(async () => { await Promise.resolve(); });
  expect(fetch).toHaveBeenCalledTimes(1);
  await act(async () => toggleStatistics());
  await act(async () => { await vi.waitFor(() => expect(client.getQueryData(queryKeys.device)).toMatchObject({ statistics: false })); });
  await vi.waitFor(() => expect(fetch.mock.calls[0][1].signal?.aborted).toBe(true));
  window.dispatchEvent(new Event('online'));
  expect(fetch).toHaveBeenCalledTimes(2);
});

it('bounds retries and cancels them when the user declines', async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
  try {
    vi.stubEnv('DEV', false);
    vi.spyOn(navigator, 'webdriver', 'get').mockReturnValue(false);
    const fetch = vi.fn(async () => Response.json('pending'));
    vi.stubGlobal('fetch', fetch);
    render(true);
    await vi.advanceTimersByTimeAsync(180_000);
    expect(fetch).toHaveBeenCalledTimes(3);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(1);
    act(() => client.setQueryData(queryKeys.device, { statistics: false }));
    await act(async () => vi.advanceTimersByTimeAsync(1));
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetch).toHaveBeenCalledTimes(4);
  } finally {
    vi.useRealTimers();
  }
});

it('keeps the library available when the reporting endpoint is unreachable', async () => {
  vi.stubEnv('DEV', false);
  vi.spyOn(navigator, 'webdriver', 'get').mockReturnValue(false);
  const warning = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('offline')));
  render(true);
  await vi.waitFor(() => expect(warning).toHaveBeenCalledWith('Daily statistics unavailable', expect.any(Error)));
  expect(host.querySelector<HTMLInputElement>('[role="switch"]')?.checked).toBe(true);
});

it('waits for the iPhone lock check on launch and resume', async () => {
  vi.stubEnv('DEV', false);
  vi.spyOn(navigator, 'webdriver', 'get').mockReturnValue(false);
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)');
  const fetch = vi.fn(async () => Response.json('sent'));
  vi.stubGlobal('fetch', fetch);
  const invoke = vi.fn().mockResolvedValueOnce({ code: true, face: false, biometry: 'none', wait: 0 })
    .mockResolvedValueOnce({ away: 301 });
  vi.stubGlobal('__TAURI_INTERNALS__', { invoke });
  vi.stubGlobal('isTauri', true);
  const stop = installAppLock();
  try {
    render(true);
    expect(fetch).not.toHaveBeenCalled();
    await act(async () => { await Promise.resolve(); });
    expect(useAppLockStore.getState().locked).toBe(true);
    await act(async () => useAppLockStore.getState().setLocked(false));
    expect(fetch).toHaveBeenCalledTimes(1);
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
    expect(useAppLockStore.getState().locked).toBe(true);
    expect(fetch).toHaveBeenCalledTimes(1);
  } finally {
    stop();
    act(() => useAppLockStore.setState(useAppLockStore.getInitialState()));
  }
});

it('counts a visible app on the next UTC day and retries after cleanup', async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-12-25T23:59:59Z'));
  try {
    vi.stubEnv('DEV', false);
    vi.spyOn(navigator, 'webdriver', 'get').mockReturnValue(false);
    const fetch = vi.fn(async () => Response.json('sent'))
      .mockResolvedValueOnce(Response.json('sent'))
      .mockResolvedValueOnce(Response.json('pending'));
    vi.stubGlobal('fetch', fetch);
    render(true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(fetch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(359_999);
    expect(fetch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(fetch).toHaveBeenCalledTimes(3);
    act(() => client.setQueryData(queryKeys.device, { statistics: false }));
    await act(async () => vi.advanceTimersByTimeAsync(1));
    await vi.advanceTimersByTimeAsync(86_400_000);
    expect(fetch).toHaveBeenCalledTimes(3);
  } finally {
    vi.useRealTimers();
  }
});
