// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useSiteActions, useSiteFeatures } from './useSiteActions';

import type { BooruSite } from '@/api';

const m = vi.hoisted(() => ({
  update: vi.fn(async (args: unknown) => args),
  remove: vi.fn(async () => undefined),
  signIn: vi.fn(async () => ({ sessionCookie: 'pass_hash=fake' as string | null, username: 'demo' as string | null })),
  removal: vi.fn(async () => ({ onlineOnly: 0, downloaded: 2 })),
  choose: vi.fn(async () => 'keep' as string | null),
  confirm: vi.fn(async () => true),
  start: vi.fn(async () => ({ status: 'started', progress: { total: 3 } })),
  capabilities: {} as Record<string, boolean>
}));
vi.mock('@/api', () => ({ api: { signInBooruSite: m.signIn, getBooruSiteRemoval: m.removal } }));
vi.mock('@/components/confirm-dialog', () => ({ useChoose: () => m.choose, useConfirm: () => m.confirm }));
vi.mock('@/hooks/device', () => ({ useDeviceProfile: () => ({ data: { capabilities: m.capabilities } }) }));
vi.mock('@/hooks/booru-sites', () => ({
  useUpdateBooruSite: () => ({ mutateAsync: m.update, isPending: false }),
  useDeleteBooruSite: () => ({ mutateAsync: m.remove }),
  useStartBooruTagRefresh: () => ({ mutateAsync: m.start }),
  useCancelBooruTagRefresh: () => ({ mutateAsync: vi.fn(async () => undefined) }),
  useBooruTagRefresh: () => ({ data: undefined })
}));
const toast = vi.hoisted(() => ({ info: vi.fn(), success: vi.fn() }));
vi.mock('sonner', () => ({ toast }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
const site = { id: 's1', name: 'Rule34', enabled: true, siteAutoFavEnabled: false } as BooruSite;

beforeEach(() => {
  vi.clearAllMocks();
  m.capabilities = {};
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

const mount = async () => {
  const result: { current: ReturnType<typeof useSiteActions> | null } = { current: null };
  function Probe() {
    result.current = useSiteActions();
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  return () => result.current!;
};

it('saves the session the sign-in window ends with, and nothing when it is closed', async () => {
  const actions = await mount();
  await act(async () => expect(await actions().signIn(site)).toBe(true));
  expect(m.update).toHaveBeenCalledWith({ id: 's1', payload: { sessionCookie: 'pass_hash=fake', username: 'demo' } });

  m.signIn.mockResolvedValueOnce({ sessionCookie: null, username: null });
  await act(async () => expect(await actions().signIn(site)).toBe(false));
  expect(m.update).toHaveBeenCalledOnce();
});

it('flips one setting and reports a failed save', async () => {
  const actions = await mount();
  await act(async () => actions().toggle(site, 'siteAutoFavEnabled'));
  expect(m.update).toHaveBeenCalledWith({ id: 's1', payload: { siteAutoFavEnabled: true } });
  m.update.mockRejectedValueOnce(new Error('Site is offline'));
  await act(async () => actions().toggle(site, 'enabled'));
  expect(actions().error).toBe('Site is offline');
});

it('deletes only after the person chooses what happens to the downloads', async () => {
  const actions = await mount();
  await act(async () => expect(await actions().remove(site)).toBe(true));
  expect(m.remove).toHaveBeenCalledWith({ id: 's1', downloaded: 'keep' });
  m.choose.mockResolvedValueOnce(null);
  await act(async () => expect(await actions().remove(site)).toBe(false));
  expect(m.remove).toHaveBeenCalledOnce();
});

it('re-reads tags only after confirming', async () => {
  const actions = await mount();
  m.confirm.mockResolvedValueOnce(false);
  await act(async () => actions().refreshTags(site));
  expect(m.start).not.toHaveBeenCalled();
  await act(async () => actions().refreshTags(site));
  expect(m.start).toHaveBeenCalledWith('s1');
});

it('says when a re-read is already running, when there is nothing to re-read, and when it fails', async () => {
  const actions = await mount();
  m.start.mockResolvedValueOnce({ status: 'busy', progress: { total: 3 } });
  await act(async () => actions().refreshTags(site));
  expect(toast.info).toHaveBeenCalledWith('A tag re-read is already running.');
  m.start.mockResolvedValueOnce({ status: 'started', progress: { total: 0 } });
  await act(async () => actions().refreshTags(site));
  expect(toast.success).toHaveBeenCalledWith('Nothing to re-read for Rule34', expect.anything());
  m.start.mockRejectedValueOnce(new Error('Site is disabled'));
  await act(async () => actions().refreshTags(site));
  expect(actions().error).toBe('Site is disabled');
});

it('reads what this build lets a site do', async () => {
  m.capabilities = { favoritesAutoSync: false, browserSignIn: true, tagRefresh: false };
  let features: ReturnType<typeof useSiteFeatures> | null = null;
  function Probe() {
    features = useSiteFeatures();
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  expect(features).toEqual({ favorites: true, automaticFavorites: false, autoFavorite: true, tagRefresh: false, signIn: true });
});
