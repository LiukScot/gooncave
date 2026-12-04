// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { ThumbnailMatching } from './ThumbnailMatching';

import { queryKeys } from '@/lib/query-keys';

const api = vi.hoisted(() => ({ getDuplicateThumbnails: vi.fn(), updateDuplicateThumbnails: vi.fn() }));
const confirm = vi.hoisted(() => vi.fn());
vi.mock('@/api', () => ({ api }));
vi.mock('@/components/confirm-dialog', () => ({ useConfirm: () => confirm }));
vi.mock('sonner', () => ({ toast: { error: vi.fn() } }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

beforeEach(() => {
  api.updateDuplicateThumbnails.mockImplementation(async (enabled: boolean) => ({ enabled }));
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  vi.clearAllMocks();
});

const render = async () => {
  const host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><ThumbnailMatching /></QueryClientProvider>));
  const box = host.querySelector<HTMLInputElement>('#duplicates-thumbnails')!;
  await act(async () => vi.waitFor(() => expect(box.disabled).toBe(false)));
  return { box, client };
};

it('turns thumbnail matching on only after the warning is accepted', async () => {
  api.getDuplicateThumbnails.mockResolvedValue({ enabled: false });
  confirm.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const { box, client } = await render();
  client.setQueryData(queryKeys.duplicates.policyStatus(), { queued: false });

  await act(async () => box.click());
  expect(confirm).toHaveBeenCalledWith(expect.stringContaining('two different pictures'), expect.objectContaining({ confirmLabel: 'Use thumbnails' }));
  expect(api.updateDuplicateThumbnails).not.toHaveBeenCalled();

  await act(async () => box.click());
  expect(api.updateDuplicateThumbnails).toHaveBeenCalledWith(true, expect.anything());
  await act(async () => vi.waitFor(() => expect(box.checked).toBe(true)));
  // The core queued a run with the new setting, so its status is read again.
  expect(client.getQueryState(queryKeys.duplicates.policyStatus())?.isInvalidated).toBe(true);
});

it('turns it off without asking', async () => {
  api.getDuplicateThumbnails.mockResolvedValue({ enabled: true });
  const { box } = await render();
  await act(async () => box.click());
  expect(confirm).not.toHaveBeenCalled();
  expect(api.updateDuplicateThumbnails).toHaveBeenCalledWith(false, expect.anything());
});

it('says when the setting could not be loaded and loads it again on request', async () => {
  api.getDuplicateThumbnails.mockRejectedValueOnce(new Error('offline')).mockResolvedValue({ enabled: false });
  const host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><ThumbnailMatching /></QueryClientProvider>));
  await act(async () => vi.waitFor(() => expect(host.querySelector('[role="alert"]')?.textContent).toContain('offline')));

  await act(async () => [...host.querySelectorAll('button')].find((button) => button.textContent === 'Load it again')?.click());
  await act(async () => vi.waitFor(() => expect(host.querySelector('[role="alert"]')).toBeNull()));
  expect(api.getDuplicateThumbnails).toHaveBeenCalledTimes(2);
});
