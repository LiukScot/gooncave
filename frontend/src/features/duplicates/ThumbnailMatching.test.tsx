// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { ThumbnailMatching } from './ThumbnailMatching';

import { queryKeys } from '@/lib/query-keys';

const api = vi.hoisted(() => ({ getDuplicateThumbnails: vi.fn(), updateDuplicateThumbnails: vi.fn() }));
const confirm = vi.hoisted(() => vi.fn());
vi.mock('@/api', () => ({ api }));
vi.mock('@/components/confirm-dialog', () => ({ useConfirm: () => confirm }));
vi.mock('sonner', () => ({ toast: { error: vi.fn() } }));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ hash, children }: { hash: string; children: ReactNode }) => <a href={`/app/settings/sync#${hash}`}>{children}</a>
}));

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

const render = async (keepAll: boolean | undefined) => {
  const host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><ThumbnailMatching keepAll={keepAll} /></QueryClientProvider>));
  const box = host.querySelector<HTMLInputElement>('#duplicates-thumbnails')!;
  await act(async () => vi.waitFor(() => expect(box.disabled).toBe(false)));
  return { box, client, host };
};

it('turns thumbnail matching on only after the warning is accepted', async () => {
  api.getDuplicateThumbnails.mockResolvedValue({ enabled: false });
  confirm.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  const { box, client } = await render(false);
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
  const { box } = await render(false);
  await act(async () => box.click());
  expect(confirm).not.toHaveBeenCalled();
  expect(api.updateDuplicateThumbnails).toHaveBeenCalledWith(false, expect.anything());
});

it('says when the setting could not be loaded and loads it again on request', async () => {
  api.getDuplicateThumbnails.mockRejectedValueOnce(new Error('offline')).mockResolvedValue({ enabled: false });
  const host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><ThumbnailMatching keepAll={false} /></QueryClientProvider>));
  await act(async () => vi.waitFor(() => expect(host.querySelector('[role="alert"]')?.textContent).toContain('offline')));

  await act(async () => [...host.querySelectorAll('button')].find((button) => button.textContent === 'Load it again')?.click());
  await act(async () => vi.waitFor(() => expect(host.querySelector('[role="alert"]')).toBeNull()));
  expect(api.getDuplicateThumbnails).toHaveBeenCalledTimes(2);
});

it('warns about similar pictures and links to Keep every file on a device that frees files', async () => {
  api.getDuplicateThumbnails.mockResolvedValue({ enabled: false });
  const freed = await render(false);
  expect(freed.host.textContent).toContain('similar pictures can be taken for copies');
  expect(freed.host.querySelector('a')?.textContent).toBe('Keep every file ›');
  expect(freed.host.querySelector('a')?.getAttribute('href')).toBe('/app/settings/sync#originals-keep-all');
  act(() => root?.unmount());

  // Until Keep every file is read, the page claims neither.
  const unknown = await render(undefined);
  expect(unknown.host.querySelector('a')).toBeNull();
});

it('is off limits on a device that keeps every file, and says why', async () => {
  api.getDuplicateThumbnails.mockResolvedValue({ enabled: false });
  const host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><ThumbnailMatching keepAll /></QueryClientProvider>));
  await act(async () => vi.waitFor(() => expect(api.getDuplicateThumbnails).toHaveBeenCalled()));

  expect(host.querySelector<HTMLInputElement>('#duplicates-thumbnails')?.disabled).toBe(true);
  expect(host.textContent).toContain('This device keeps every file, so it compares the originals instead.');
  expect(host.querySelector('a')?.textContent).toBe('Change in Backup & sync ›');
});
