// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { DEFAULT_SHORTCUTS, type ShortcutBindings } from './shortcuts';
import { dialogOwnsKey, useShortcuts, useUpdateShortcuts } from './useShortcuts';

import { queryKeys } from '@/lib/query-keys';

const api = vi.hoisted(() => ({ getShortcuts: vi.fn(), updateShortcuts: vi.fn() }));
vi.mock('@/api', () => ({ api }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let client: QueryClient;

/** Renders a hook and hands back whatever it returned last. */
const renderHook = async <T,>(hook: () => T) => {
  const result = { current: undefined as T };
  function Probe() {
    result.current = hook();
    return null;
  }
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<QueryClientProvider client={client}><Probe /></QueryClientProvider>));
  return result;
};

const deferred = <T,>() => {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

const bindings = (overrides: Partial<ShortcutBindings>): ShortcutBindings => ({ ...DEFAULT_SHORTCUTS, ...overrides });
const cached = () => client.getQueryData<{ bindings: Record<string, string> }>(queryKeys.settings.shortcuts())?.bindings;

beforeEach(() => {
  api.getShortcuts.mockReset();
  api.updateShortcuts.mockReset();
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

describe('useShortcuts', () => {
  it('uses the defaults until the server answers, then fills gaps with them', async () => {
    const answer = deferred<{ bindings: Record<string, string> }>();
    api.getShortcuts.mockReturnValue(answer.promise);
    const result = await renderHook(useShortcuts);
    expect(result.current).toEqual(DEFAULT_SHORTCUTS);
    await act(async () => answer.resolve({ bindings: { next: 'l' } }));
    await act(async () => vi.waitFor(() => expect(result.current).toEqual(bindings({ next: 'l' }))));
  });
});

describe('useUpdateShortcuts', () => {
  it('shows the new key at once and sends quick saves one after another', async () => {
    api.getShortcuts.mockResolvedValue({ bindings: {} });
    const first = deferred<{ bindings: Record<string, string> }>();
    const second = deferred<{ bindings: Record<string, string> }>();
    api.updateShortcuts.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const result = await renderHook(useUpdateShortcuts);

    await act(async () => {
      result.current.mutate(bindings({ next: 'l' }));
    });
    expect(cached()).toEqual(bindings({ next: 'l' }));
    await act(async () => {
      result.current.mutate(bindings({ next: 'l', prev: 'h' }));
    });
    expect(api.updateShortcuts).toHaveBeenCalledOnce();

    await act(async () => first.resolve({ bindings: bindings({ next: 'l' }) }));
    expect(api.updateShortcuts).toHaveBeenCalledTimes(2);
    expect(api.updateShortcuts.mock.calls[1][0]).toEqual(bindings({ next: 'l', prev: 'h' }));
    await act(async () => second.resolve({ bindings: bindings({ next: 'l', prev: 'h' }) }));
    await act(async () => vi.waitFor(() => expect(cached()).toEqual(bindings({ next: 'l', prev: 'h' }))));
  });

  it('sends the next save after one that failed, and puts the failed key back', async () => {
    // The refetch after the failure never answers, so only the rollback can restore the key.
    api.getShortcuts.mockReturnValue(new Promise(() => {}));
    const result = await renderHook(useUpdateShortcuts);
    client.setQueryData(queryKeys.settings.shortcuts(), { bindings: { next: 'j' } });
    api.updateShortcuts.mockRejectedValueOnce(new Error('offline'));

    await act(async () => {
      await result.current.mutateAsync(bindings({ next: 'l' })).catch(() => undefined);
    });
    expect(cached()).toEqual({ next: 'j' });

    api.updateShortcuts.mockResolvedValueOnce({ bindings: bindings({ next: 'k' }) });
    await act(async () => {
      await result.current.mutateAsync(bindings({ next: 'k' }));
    });
    expect(api.updateShortcuts).toHaveBeenCalledTimes(2);
  });
});

describe('dialogOwnsKey', () => {
  it('leaves a key to an open dialog or to whoever handled it first', () => {
    const plain = new KeyboardEvent('keydown', { key: 'Escape', cancelable: true });
    expect(dialogOwnsKey(plain)).toBe(false);

    const handled = new KeyboardEvent('keydown', { key: 'Escape', cancelable: true });
    handled.preventDefault();
    expect(dialogOwnsKey(handled)).toBe(true);

    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.append(dialog);
    expect(dialogOwnsKey(plain)).toBe(true);
  });
});
