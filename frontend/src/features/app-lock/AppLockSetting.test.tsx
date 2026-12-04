// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useAppLockStore } from './appLock';
import { AppLockSetting } from './AppLockSetting';

const invoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args), isTauri: () => true }));
vi.mock('@/lib/windowErrorLog', () => ({ logDeveloper: vi.fn() }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

/** Answers each `app_lock` action from a table; an action the test did not expect fails it. */
const answer = (answers: Record<string, unknown>) =>
  invoke.mockImplementation((_command: string, { action }: { action: string }) =>
    action in answers ? Promise.resolve(answers[action]) : Promise.reject(new Error(`unexpected ${action}`))
  );
const actions = () => invoke.mock.calls.map(([, args]) => (args as { action: string }).action);

const render = async () => {
  const host = document.createElement('div');
  host.id = 'root';
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root?.render(<AppLockSetting />));
};

const toggle = async (id: string) => {
  await act(async () => (document.getElementById(id) as HTMLInputElement).click());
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
const alert = () => document.querySelector('[role="alert"]')?.textContent;
const title = () => document.querySelector('[role="dialog"] .app-lock-title')?.textContent ?? null;

beforeEach(() => {
  invoke.mockReset();
  localStorage.clear();
  useAppLockStore.setState({ code: false, face: false, enabled: false, known: true, locked: false, biometry: 'faceID' });
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

describe('the code lock', () => {
  it('turns on after the same code twice', async () => {
    answer({ set: null });
    await render();
    await toggle('extra-appLock');
    expect(title()).toBe('Choose a code');
    await type('2580');
    await click('Next');
    expect(title()).toBe('Enter it again');
    await type('2580');
    await click('Turn on the code');
    expect(invoke).toHaveBeenCalledWith('app_lock', { action: 'set', code: '2580' });
    expect(useAppLockStore.getState().code).toBe(true);
    expect(title()).toBeNull();
  });

  it('starts over when the second code differs', async () => {
    await render();
    await toggle('extra-appLock');
    await type('2580');
    await click('Next');
    await type('1111');
    await click('Turn on the code');
    expect(title()).toBe('Choose a code');
    expect(document.querySelector('.app-lock-message')?.textContent).toBe('The codes did not match. Choose a new one.');
    expect(invoke).not.toHaveBeenCalled();
  });

  it('asks for Face ID before adding a code next to it', async () => {
    useAppLockStore.setState({ face: true, enabled: true });
    answer({ biometric: { ok: false } });
    await render();
    await toggle('extra-appLock');
    await type('2580');
    await click('Next');
    await type('2580');
    await click('Turn on the code');
    expect(actions()).toEqual(['biometric']);
    expect(useAppLockStore.getState().code).toBe(false);
    expect(document.querySelector('.app-lock-message')?.textContent).toBe('Face ID did not unlock.');
  });

  it('turns off only after the current code', async () => {
    useAppLockStore.setState({ code: true, enabled: true });
    answer({ check: { ok: true, wait: 0 }, clear: null });
    await render();
    await toggle('extra-appLock');
    expect(title()).toBe('Turn off the code');
    await type('2580');
    await click('Turn off the code');
    expect(actions()).toEqual(['check', 'clear']);
    expect(useAppLockStore.getState()).toMatchObject({ code: false, enabled: false });
  });

  it('stays on and says why when turning off fails', async () => {
    useAppLockStore.setState({ code: true, enabled: true });
    answer({ check: { ok: true, wait: 0 } });
    await render();
    await toggle('extra-appLock');
    await type('2580');
    await click('Turn off the code');
    expect(useAppLockStore.getState().code).toBe(true);
    expect(alert()).toBe('unexpected clear');
  });

  it('closes without a change on Cancel', async () => {
    await render();
    await toggle('extra-appLock');
    await click('Cancel');
    expect(title()).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe('the Face ID lock', () => {
  it('turns on only after Face ID works once', async () => {
    answer({ biometric: { ok: true }, faceOn: null });
    await render();
    await toggle('extra-faceLock');
    expect(actions()).toEqual(['biometric', 'faceOn']);
    expect(useAppLockStore.getState().face).toBe(true);
  });

  it('stays off when Face ID fails', async () => {
    answer({ biometric: { ok: false } });
    await render();
    await toggle('extra-faceLock');
    expect(actions()).toEqual(['biometric']);
    expect(useAppLockStore.getState().face).toBe(false);
    expect(alert()).toBe('Face ID did not work, so it stays off.');
  });

  it('asks the code before turning Face ID on next to it', async () => {
    useAppLockStore.setState({ code: true, enabled: true });
    answer({ check: { ok: true, wait: 0 }, biometric: { ok: true }, faceOn: null });
    await render();
    await toggle('extra-faceLock');
    expect(title()).toBe('Turn on Face ID');
    await type('2580');
    await click('Continue');
    expect(actions()).toEqual(['check', 'biometric', 'faceOn']);
    expect(useAppLockStore.getState().face).toBe(true);
  });

  it('stays listed to be turned off after Face ID goes away', async () => {
    useAppLockStore.setState({ face: true, enabled: true, biometry: 'none' });
    await render();
    expect(document.querySelector('label[for="extra-faceLock"]')?.textContent).toBe('Face ID');
  });

  it('is not listed on an iPhone without Face ID or Touch ID', async () => {
    useAppLockStore.setState({ biometry: 'none' });
    await render();
    expect(document.getElementById('extra-faceLock')).toBeNull();
  });
});
