// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useAppLockStore } from './appLock';
import { CodeSheet } from './CodeSheet';
import { UnlockForm } from './UnlockForm';

import { logDeveloper } from '@/lib/windowErrorLog';

const invoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args), isTauri: () => true }));
vi.mock('@/lib/windowErrorLog', () => ({ logDeveloper: vi.fn() }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
const onUnlocked = vi.fn();

const render = async (askAtOnce = false) => {
  const host = document.createElement('div');
  host.id = 'root';
  document.body.append(host);
  root = createRoot(host);
  await act(async () => {
    root?.render(
      <CodeSheet title="GoonCave is locked">
        <UnlockForm submitLabel="Unlock" askAtOnce={askAtOnce} onUnlocked={onUnlocked} />
      </CodeSheet>
    );
  });
  return host;
};

const button = (name: string) => {
  const found = [...document.querySelectorAll('button')].find(
    (element) => element.getAttribute('aria-label') === name || element.textContent === name
  );
  if (!found) throw new Error(`No button "${name}"`);
  return found;
};
const click = async (name: string) => {
  await act(async () => button(name).click());
};
const type = async (digits: string) => {
  for (const digit of digits) await click(digit);
};
const key = async (name: string) => {
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent('keydown', { key: name, cancelable: true }));
  });
};
const message = () => document.querySelector('.app-lock-message')?.textContent;

beforeEach(() => {
  invoke.mockReset();
  onUnlocked.mockReset();
  useAppLockStore.setState({ code: true, face: false, known: true, biometry: 'faceID' });
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
});

describe('UnlockForm with the code on', () => {
  it('unlocks with the right code', async () => {
    invoke.mockResolvedValueOnce({ ok: true, wait: 0 });
    await render();
    await type('1234');
    await click('Unlock');
    expect(invoke).toHaveBeenCalledWith('app_lock', { action: 'check', code: '1234' });
    expect(onUnlocked).toHaveBeenCalledOnce();
  });

  it('cannot submit fewer than four digits', async () => {
    await render();
    await type('123');
    expect(button('Unlock').disabled).toBe(true);
    await key('Enter');
    expect(invoke).not.toHaveBeenCalled();
  });

  it('types and submits from a hardware keyboard', async () => {
    invoke.mockResolvedValueOnce({ ok: true, wait: 0 });
    await render();
    for (const digit of '98765') await key(digit);
    await key('Backspace');
    await key('Enter');
    expect(invoke).toHaveBeenCalledWith('app_lock', { action: 'check', code: '9876' });
  });

  it('stops at twelve digits', async () => {
    await render();
    await type('1234567890123');
    expect(document.querySelectorAll('.app-lock-dot.is-filled')).toHaveLength(12);
  });

  it('clears a wrong code and says so', async () => {
    invoke.mockResolvedValueOnce({ ok: false, wait: 0 });
    await render();
    await type('0000');
    await click('Unlock');
    expect(onUnlocked).not.toHaveBeenCalled();
    expect(message()).toBe('Wrong code.');
    expect(document.querySelectorAll('.app-lock-dot.is-filled')).toHaveLength(0);
  });

  it('blocks the keypad while the wait counts down', async () => {
    vi.useFakeTimers();
    invoke.mockResolvedValueOnce({ ok: false, wait: 61 });
    await render();
    await type('0000');
    await click('Unlock');
    expect(message()).toBe('Too many wrong codes. Try again in 2 min.');
    await type('1111');
    expect(button('Unlock').disabled).toBe(true);
    // Each second's timer starts after the previous one re-renders.
    await act(async () => vi.advanceTimersByTime(1000));
    expect(message()).toBe('Too many wrong codes. Try again in 1 min.');
    for (let second = 0; second < 60; second += 1) await act(async () => vi.advanceTimersByTime(1000));
    expect(button('Unlock').disabled).toBe(false);
  });

  it('asks the iPhone for the wait left when the app comes back', async () => {
    invoke.mockResolvedValueOnce({ ok: false, wait: 60 * 60 });
    await render();
    await type('0000');
    await click('Unlock');
    expect(message()).toBe('Too many wrong codes. Try again in 60 min.');
    // iOS froze the page's timers while the app was away; the iPhone's clock kept counting.
    invoke.mockResolvedValueOnce({ code: true, face: false, biometry: 'faceID', wait: 0 });
    await act(async () => document.dispatchEvent(new Event('visibilitychange')));
    expect(invoke).toHaveBeenLastCalledWith('app_lock', { action: 'state', code: undefined });
    expect(message()).toBe('Enter your code.');
    await type('1111');
    expect(button('Unlock').disabled).toBe(false);
  });

  it('keeps the keypad blocked when the iPhone does not say the wait left', async () => {
    invoke.mockResolvedValueOnce({ ok: false, wait: 60 * 60 });
    await render();
    await type('0000');
    await click('Unlock');
    invoke.mockRejectedValueOnce(new Error('keychain unavailable'));
    await act(async () => document.dispatchEvent(new Event('visibilitychange')));
    expect(logDeveloper).toHaveBeenCalledWith(expect.stringContaining('keychain unavailable'));
    await type('1111');
    expect(button('Unlock').disabled).toBe(true);
  });

  it('says a long wait in minutes', async () => {
    invoke.mockResolvedValueOnce({ ok: false, wait: 5 * 60 });
    await render();
    await type('0000');
    await click('Unlock');
    expect(message()).toBe('Too many wrong codes. Try again in 5 min.');
  });

  it('shows the error when the check fails', async () => {
    invoke.mockRejectedValueOnce(new Error('keychain unavailable'));
    await render();
    await type('1234');
    await click('Unlock');
    expect(message()).toBe('keychain unavailable');
    expect(onUnlocked).not.toHaveBeenCalled();
  });
});

describe('UnlockForm with Face ID on', () => {
  it('offers Face ID alone when the code is off', async () => {
    useAppLockStore.setState({ code: false, face: true });
    invoke.mockResolvedValueOnce({ ok: false });
    await render();
    expect(document.querySelector('.app-lock-keys')).toBeNull();
    await click('Unlock with Face ID');
    expect(message()).toBe('Face ID did not unlock. Try again.');
    expect(onUnlocked).not.toHaveBeenCalled();
  });

  it('says nothing when the person chose the code instead', async () => {
    useAppLockStore.setState({ code: true, face: true });
    invoke.mockResolvedValueOnce({ ok: false, fallback: true });
    await render();
    await click('Unlock with Face ID');
    expect(message()).toBe('Enter your code.');
  });

  it('asks for Face ID once when the lock screen shows', async () => {
    useAppLockStore.setState({ code: true, face: true });
    invoke.mockResolvedValue({ ok: true });
    await render(true);
    await vi.waitFor(() => expect(onUnlocked).toHaveBeenCalledOnce());
    document.dispatchEvent(new Event('visibilitychange'));
    expect(invoke).toHaveBeenCalledOnce();
  });

  it('offers both while the iPhone has not said which lock is on', async () => {
    useAppLockStore.setState({ code: false, face: false, known: false });
    await render();
    expect(document.querySelector('.app-lock-keys')).not.toBeNull();
    expect(button('Unlock with Face ID')).toBeTruthy();
  });
});

describe('CodeSheet', () => {
  it('keeps the app inert until the last sheet closes', async () => {
    const host = await render();
    const second = createRoot(document.createElement('div'));
    await act(async () => second.render(<CodeSheet title="Turn off the code">{null}</CodeSheet>));
    expect(host.inert).toBe(true);
    await act(async () => second.unmount());
    expect(host.inert).toBe(true);
    await act(async () => root?.unmount());
    root = null;
    expect(host.inert).toBe(false);
  });
});
