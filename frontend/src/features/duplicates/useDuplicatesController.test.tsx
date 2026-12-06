// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type { DuplicatesViewProps } from './DuplicatesView';
import { useDuplicatesController } from './useDuplicatesController';

import type { DeviceProfile, DuplicatePolicyRun, DuplicateSettings } from '@/api';

const api = vi.hoisted(() => ({
  getDuplicateSettings: vi.fn(),
  updateDuplicateSettings: vi.fn(),
  getBooruSites: vi.fn(),
  getDuplicatePolicyStatus: vi.fn(),
  previewDuplicatePolicy: vi.fn(),
  confirmDuplicatePolicy: vi.fn(),
  retryDuplicatePolicy: vi.fn()
}));
const confirm = vi.hoisted(() => vi.fn());
vi.mock('@/api', () => ({ api }));
vi.mock('@/components/confirm-dialog', () => ({ useConfirm: () => confirm }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let view: DuplicatesViewProps;

const plan = (counts: Partial<DuplicatePolicyRun['counts']> = {}): DuplicatePolicyRun => ({
  id: 'plan-1', kind: 'preview', status: 'ready', style: 'preferred_only', preferredProviders: [],
  reason: 'settings-preview', totalGroups: 1, processedGroups: 1,
  counts: { added: 0, removed: 0, reused: 0, deleted: 0, needsAttention: 0, ...counts },
  error: null, createdAt: '', updatedAt: '', completedAt: '', actions: []
});

beforeEach(() => {
  api.getBooruSites.mockResolvedValue([{ id: 's1', presetKey: 'E621', name: 'e621', baseUrl: 'https://e621.net' }]);
  api.getDuplicatePolicyStatus.mockResolvedValue({ latestRun: null, queued: false });
  api.confirmDuplicatePolicy.mockResolvedValue({ status: 'queued' });
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.clearAllMocks();
});

function Probe() {
  view = useDuplicatesController({ authUser: { capabilities: {} } as DeviceProfile }).viewProps;
  return null;
}

const render = async (settings: DuplicateSettings) => {
  api.getDuplicateSettings.mockResolvedValue(settings);
  root = createRoot(document.createElement('div'));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><Probe /></QueryClientProvider>));
  await act(async () => vi.waitFor(() => expect(view.loading).toBe(false)));
};

it('applies Keep every favorite at once when nothing is removed or deleted', async () => {
  await render({ enabled: false, style: null, preferredProviders: [] });
  expect(view.choice).toBe('off');
  api.previewDuplicatePolicy.mockResolvedValue(plan({ added: 3 }));

  await act(async () => view.choose('favorite_all'));
  await act(async () => vi.waitFor(() => expect(api.confirmDuplicatePolicy).toHaveBeenCalledWith('plan-1', expect.anything())));
  expect(api.previewDuplicatePolicy).toHaveBeenCalledWith({ style: 'favorite_all', preferredProviders: [] }, expect.anything());
  expect(confirm).not.toHaveBeenCalled();
});

it('waits for a site, then asks before removing favorites and keeps the saved choice on a no', async () => {
  await render({ enabled: true, style: 'favorite_all', preferredProviders: [] });
  await act(async () => view.choose('preferred_only'));
  expect(api.previewDuplicatePolicy).not.toHaveBeenCalled();
  expect(view.choice).toBe('preferred_only');

  await act(async () => view.toggleSite('E621'));
  expect(view.sitesUnsaved).toBe(true);
  api.previewDuplicatePolicy.mockResolvedValue(plan({ removed: 2, deleted: 1 }));
  confirm.mockResolvedValue(false);
  await act(async () => view.saveSites());
  await act(async () => vi.waitFor(() => expect(confirm).toHaveBeenCalled()));

  expect(confirm.mock.calls[0]?.[0]).toBe('GoonCave removes 2 favorites on the sites you did not choose and deletes 1 extra file, keeping one file for each picture.');
  expect(api.confirmDuplicatePolicy).not.toHaveBeenCalled();
  await act(async () => vi.waitFor(() => expect(view.choice).toBe('favorite_all')));
});

it('applies chosen sites after a yes', async () => {
  await render({ enabled: false, style: null, preferredProviders: [] });
  await act(async () => view.choose('preferred_only'));
  await act(async () => view.toggleSite('E621'));
  api.previewDuplicatePolicy.mockResolvedValue(plan({ removed: 1 }));
  confirm.mockResolvedValue(true);
  await act(async () => view.saveSites());
  await act(async () => vi.waitFor(() => expect(api.confirmDuplicatePolicy).toHaveBeenCalledWith('plan-1', expect.anything())));
  expect(api.previewDuplicatePolicy).toHaveBeenCalledWith({ style: 'preferred_only', preferredProviders: ['E621'] }, expect.anything());
});

it('says when the copies could not be planned', async () => {
  await render({ enabled: false, style: null, preferredProviders: [] });
  api.previewDuplicatePolicy.mockResolvedValue({ ...plan(), status: 'failed', error: 'disk full' });
  await act(async () => view.choose('favorite_all'));
  await act(async () => vi.waitFor(() => expect(view.error).toBe('disk full')));
  expect(api.confirmDuplicatePolicy).not.toHaveBeenCalled();
});

it('turns the policy off with Do nothing', async () => {
  await render({ enabled: true, style: 'favorite_all', preferredProviders: [] });
  api.updateDuplicateSettings.mockResolvedValue({ enabled: false, style: 'favorite_all', preferredProviders: [] });
  await act(async () => view.choose('off'));
  await act(async () => vi.waitFor(() => expect(api.updateDuplicateSettings).toHaveBeenCalledWith({ enabled: false })));
});

it('asks to keep the sites only when they differ from the saved ones', async () => {
  await render({ enabled: true, style: 'preferred_only', preferredProviders: ['E621'] });
  expect(view.providers).toEqual([{ key: 'E621', label: 'e621', url: 'https://e621.net' }]);
  expect(view.chosenSites).toEqual(['E621']);
  expect(view.sitesUnsaved).toBe(false);

  await act(async () => view.toggleSite('E621'));
  expect(view.chosenSites).toEqual([]);
  expect(view.sitesUnsaved).toBe(true);
});

it('shows a failed run and tries it again', async () => {
  api.getDuplicatePolicyStatus.mockResolvedValue({ latestRun: { ...plan(), kind: 'apply', status: 'partial', error: 'e621 did not answer' }, queued: false });
  api.retryDuplicatePolicy.mockResolvedValue({ status: 'queued' });
  await render({ enabled: true, style: 'favorite_all', preferredProviders: [] });
  await act(async () => vi.waitFor(() => expect(view.runError).toBe('e621 did not answer')));
  await act(async () => view.retry());
  await act(async () => vi.waitFor(() => expect(api.retryDuplicatePolicy).toHaveBeenCalled()));
});
