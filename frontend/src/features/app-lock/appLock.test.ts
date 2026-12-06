// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args), isTauri: () => true }));
const logDeveloper = vi.hoisted(() => vi.fn());
vi.mock('@/lib/windowErrorLog', () => ({ logDeveloper }));

const IPHONE = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)';

// The store reads the launch hint when its module loads, so each test loads it fresh.
const load = async () => {
  vi.resetModules();
  return import('./appLock');
};

const setVisibility = (state: DocumentVisibilityState) => {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state });
  document.dispatchEvent(new Event('visibilitychange'));
};

beforeEach(() => {
  Object.defineProperty(navigator, 'userAgent', { configurable: true, get: () => IPHONE });
  localStorage.clear();
  invoke.mockReset();
  logDeveloper.mockReset();
});

let uninstall = () => {};

afterEach(() => {
  uninstall();
  vi.useRealTimers();
});

describe('app lock store', () => {
  it('locks the first frame when the last run had a lock on', async () => {
    localStorage.setItem('gooncave.appLock', '1');
    const { useAppLockStore } = await load();
    expect(useAppLockStore.getState()).toMatchObject({ locked: true, enabled: true, known: false });
  });

  it('opens and forgets the hint once no lock is on', async () => {
    localStorage.setItem('gooncave.appLock', '1');
    const { useAppLockStore } = await load();
    useAppLockStore.getState().setLocks({ code: false, face: false });
    expect(useAppLockStore.getState()).toMatchObject({ locked: false, enabled: false, known: true });
    expect(localStorage.getItem('gooncave.appLock')).toBeNull();
  });

  it('keeps the other lock when one changes', async () => {
    const { useAppLockStore } = await load();
    useAppLockStore.getState().setLocks({ code: true, face: false });
    useAppLockStore.getState().setLocks({ face: true });
    expect(useAppLockStore.getState()).toMatchObject({ code: true, face: true, enabled: true });
    expect(localStorage.getItem('gooncave.appLock')).toBe('1');
  });
});

describe('installAppLock', () => {
  it('locks at launch when the iPhone says a lock is on', async () => {
    invoke.mockResolvedValueOnce({ code: false, face: true, biometry: 'faceID', wait: 0 });
    const { installAppLock, useAppLockStore } = await load();
    uninstall = installAppLock();
    await vi.waitFor(() => expect(useAppLockStore.getState().known).toBe(true));
    expect(useAppLockStore.getState()).toMatchObject({ locked: true, face: true, biometry: 'faceID' });
    expect(invoke).toHaveBeenCalledWith('app_lock', { action: 'state', code: undefined });
  });

  it('stays locked when the lock does not answer', async () => {
    localStorage.setItem('gooncave.appLock', '1');
    invoke.mockRejectedValueOnce(new Error('keychain unavailable'));
    const { installAppLock, useAppLockStore } = await load();
    uninstall = installAppLock();
    // Checked once the failure was handled, so a handler that opened the app would be caught.
    await vi.waitFor(() => expect(logDeveloper).toHaveBeenCalledOnce());
    expect(useAppLockStore.getState().locked).toBe(true);
  });

  it('stays locked when the answer is malformed', async () => {
    localStorage.setItem('gooncave.appLock', '1');
    invoke.mockResolvedValueOnce({ code: 'yes' });
    const { installAppLock, useAppLockStore } = await load();
    uninstall = installAppLock();
    // Checked once the failure was handled, so a handler that opened the app would be caught.
    await vi.waitFor(() => expect(logDeveloper).toHaveBeenCalledOnce());
    expect(useAppLockStore.getState()).toMatchObject({ locked: true, known: false });
  });

  it('locks again only after the iPhone says the app was away long enough', async () => {
    invoke.mockResolvedValueOnce({ code: true, face: false, biometry: 'none', wait: 0 });
    const { installAppLock, useAppLockStore, LOCK_AFTER_MS } = await load();
    uninstall = installAppLock();
    await vi.waitFor(() => expect(useAppLockStore.getState().known).toBe(true));
    useAppLockStore.getState().setLocked(false);

    invoke.mockResolvedValueOnce({ away: LOCK_AFTER_MS / 1000 - 1 });
    setVisibility('visible');
    await vi.waitFor(() => expect(invoke).toHaveBeenLastCalledWith('app_lock', { action: 'away', code: undefined }));
    // Lets the answer's handler run before the check.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(useAppLockStore.getState().locked).toBe(false);

    invoke.mockResolvedValueOnce({ away: LOCK_AFTER_MS / 1000 });
    setVisibility('visible');
    await vi.waitFor(() => expect(useAppLockStore.getState().locked).toBe(true));
  });

  it('ignores the page clock, which follows the one the person can set', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    invoke.mockResolvedValueOnce({ code: true, face: false, biometry: 'none', wait: 0 });
    const { installAppLock, useAppLockStore, LOCK_AFTER_MS } = await load();
    uninstall = installAppLock();
    await vi.waitFor(() => expect(useAppLockStore.getState().known).toBe(true));
    useAppLockStore.getState().setLocked(false);

    // Away for an hour, with the clock set back by an hour meanwhile.
    setVisibility('hidden');
    vi.setSystemTime(Date.now() - 60 * 60_000);
    invoke.mockResolvedValueOnce({ away: 60 * 60 });
    setVisibility('visible');
    await vi.waitFor(() => expect(useAppLockStore.getState().locked).toBe(true));
    expect(LOCK_AFTER_MS).toBeLessThan(60 * 60_000);
  });

  it('locks at once when the page clock already says the app was away long enough', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    invoke.mockResolvedValueOnce({ code: true, face: false, biometry: 'none', wait: 0 });
    const { installAppLock, useAppLockStore, LOCK_AFTER_MS } = await load();
    uninstall = installAppLock();
    await vi.waitFor(() => expect(useAppLockStore.getState().known).toBe(true));
    useAppLockStore.getState().setLocked(false);

    setVisibility('hidden');
    vi.advanceTimersByTime(LOCK_AFTER_MS);
    setVisibility('visible');
    expect(useAppLockStore.getState().locked).toBe(true);
  });

  it('locks when the iPhone cannot tell how long the app was away', async () => {
    invoke.mockResolvedValueOnce({ code: false, face: true, biometry: 'faceID', wait: 0 });
    const { installAppLock, useAppLockStore } = await load();
    uninstall = installAppLock();
    await vi.waitFor(() => expect(useAppLockStore.getState().known).toBe(true));
    useAppLockStore.getState().setLocked(false);

    invoke.mockRejectedValueOnce(new Error('no answer'));
    setVisibility('visible');
    await vi.waitFor(() => expect(useAppLockStore.getState().locked).toBe(true));
    expect(logDeveloper).toHaveBeenCalledOnce();
  });

  it('asks nothing on a return while no lock is on', async () => {
    invoke.mockResolvedValueOnce({ code: false, face: false, biometry: 'faceID', wait: 0 });
    const { installAppLock, useAppLockStore } = await load();
    uninstall = installAppLock();
    await vi.waitFor(() => expect(useAppLockStore.getState().known).toBe(true));
    setVisibility('visible');
    expect(invoke).toHaveBeenCalledOnce();
  });

  it('does nothing outside the iPhone app', async () => {
    Object.defineProperty(navigator, 'userAgent', { configurable: true, get: () => 'Mozilla/5.0 (X11; Linux x86_64)' });
    const { installAppLock } = await load();
    uninstall = installAppLock();
    expect(invoke).not.toHaveBeenCalled();
  });
});
