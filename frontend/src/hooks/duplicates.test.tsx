// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  policyStatusInterval,
  useConfirmDuplicatePolicy,
  useDuplicatePolicyStatus,
  useDuplicateSettings,
  useRetryDuplicatePolicy,
  useUpdateDuplicateSettings
} from './duplicates';

import { api } from '@/api';
import { queryKeys } from '@/lib/query-keys';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const mount = async (probe: () => null) => {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const Probe = probe;
  root = createRoot(document.createElement('div'));
  await act(async () => {
    root?.render(<QueryClientProvider client={queryClient}><Probe /></QueryClientProvider>);
  });
  return queryClient;
};

describe('policyStatusInterval', () => {
  it('asks often while a run is queued or running', () => {
    expect(policyStatusInterval({ queued: true, latestRun: null }, false)).toBe(800);
    expect(policyStatusInterval({ queued: false, latestRun: { status: 'running' } }, false)).toBe(800);
  });

  it('asks slowly while the page watches, and never otherwise', () => {
    expect(policyStatusInterval({ queued: false, latestRun: { status: 'completed' } }, true)).toBe(30_000);
    expect(policyStatusInterval({ queued: false, latestRun: { status: 'completed' } }, false)).toBe(false);
    expect(policyStatusInterval(undefined, false)).toBe(false);
  });
});

it('reads the settings and the status only when enabled', async () => {
  const settings = vi.spyOn(api, 'getDuplicateSettings').mockResolvedValue({ enabled: true } as never);
  const status = vi.spyOn(api, 'getDuplicatePolicyStatus').mockResolvedValue({ queued: false, latestRun: null } as never);
  await mount(() => {
    useDuplicateSettings({ enabled: false });
    useDuplicatePolicyStatus({ enabled: false });
    return null;
  });
  expect(settings).not.toHaveBeenCalled();
  expect(status).not.toHaveBeenCalled();
  act(() => root?.unmount());
  const queryClient = await mount(() => {
    useDuplicateSettings();
    useDuplicatePolicyStatus();
    return null;
  });
  expect(queryClient.getQueryData(queryKeys.duplicates.settings())).toEqual({ enabled: true });
  expect(queryClient.getQueryData(queryKeys.duplicates.policyStatus())).toEqual({ queued: false, latestRun: null });
});

it('shows turned-off settings at once and asks for them again', async () => {
  vi.spyOn(api, 'updateDuplicateSettings').mockResolvedValue({ enabled: false } as never);
  let turnOff = async () => {};
  const queryClient = await mount(() => {
    const update = useUpdateDuplicateSettings();
    turnOff = async () => { await update.mutateAsync({ enabled: false }); };
    return null;
  });
  queryClient.setQueryData(queryKeys.duplicates.settings(), { enabled: true });
  await act(turnOff);
  expect(queryClient.getQueryData(queryKeys.duplicates.settings())).toEqual({ enabled: false });
  expect(queryClient.getQueryState(queryKeys.duplicates.settings())?.isInvalidated).toBe(true);
});

it('asks for the run status again once the worker can have picked up a confirmed or retried run', async () => {
  vi.useFakeTimers();
  vi.spyOn(api, 'confirmDuplicatePolicy').mockResolvedValue({} as never);
  vi.spyOn(api, 'retryDuplicatePolicy').mockResolvedValue({} as never);
  const actions: Record<string, () => Promise<unknown>> = {};
  const queryClient = await mount(() => {
    const confirm = useConfirmDuplicatePolicy();
    const retry = useRetryDuplicatePolicy();
    actions.confirm = () => confirm.mutateAsync({} as never);
    actions.retry = () => retry.mutateAsync();
    return null;
  });
  const status = () => queryClient.getQueryState(queryKeys.duplicates.policyStatus())?.isInvalidated;
  for (const [name, wait] of [['confirm', 2500], ['retry', 1800]] as const) {
    queryClient.setQueryData(queryKeys.duplicates.settings(), {});
    queryClient.setQueryData(queryKeys.duplicates.policyStatus(), {});
    await act(async () => { await actions[name](); });
    // A confirmed run turns the policy on.
    expect(queryClient.getQueryState(queryKeys.duplicates.settings())?.isInvalidated, name).toBe(name === 'confirm');
    expect(status(), name).toBe(false);
    act(() => { vi.advanceTimersByTime(wait); });
    expect(status(), name).toBe(true);
  }
});
