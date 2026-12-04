// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useTagChoice } from './useTagSubscriptionAction';

import type { ChoiceAction } from '@/components/confirm-dialog';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({
  choose: vi.fn(),
  saveBlacklist: vi.fn(async () => undefined),
  addTag: vi.fn(async () => undefined)
}));
vi.mock('@/components/confirm-dialog', () => ({ useChoose: () => mocks.choose }));
vi.mock('@/hooks/device', () => ({ useDeviceProfile: () => ({ data: { capabilities: {} } }) }));
vi.mock('@/hooks/settings', () => ({
  useSubscriptionTags: () => ({ data: { tags: [], artists: [] } }),
  useAddSubscriptionTag: () => ({ mutateAsync: mocks.addTag }),
  useUpdateSubscriptionTags: () => ({ mutateAsync: vi.fn() }),
  useArtistSubscriptionMutation: () => ({ mutateAsync: vi.fn() }),
  useBlacklistSettings: () => ({ tags: [] }),
  useUpdateBlacklistSettings: () => ({ mutateAsync: mocks.saveBlacklist })
}));
vi.mock('@/api', () => ({ api: { getBlacklist: async () => ({ tags: ['gore'] }) } }));
vi.mock('sonner', () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

let chooseTag: ReturnType<typeof useTagChoice>;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  function Probe() {
    chooseTag = useTagChoice();
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root.render(<Probe />));
});

afterEach(() => {
  act(() => root.unmount());
  vi.clearAllMocks();
});

const search: ChoiceAction<'search'>[] = [{ value: 'search', label: 'Search in Explore' }];
const offered = () =>
  (mocks.choose.mock.calls[0][1] as { actions: ChoiceAction<string>[] }).actions.map((action) => action.value);

it('returns the search chosen, after the view’s own searches', async () => {
  mocks.choose.mockResolvedValueOnce('search');
  expect(await chooseTag('cat', 'general', search)).toBe('search');
  expect(offered()).toEqual(['search', 'subscribe', 'blacklist']);
});

it('leaves out subscribing where the view has no subscriptions', async () => {
  mocks.choose.mockResolvedValueOnce(null);
  expect(await chooseTag('cat', 'general', search, false)).toBeNull();
  expect(offered()).toEqual(['search', 'blacklist']);
});

it('runs a subscription or blacklist choice itself and returns no search', async () => {
  mocks.choose.mockResolvedValueOnce('blacklist');
  expect(await chooseTag('Cat', 'general', search)).toBeNull();
  expect(mocks.saveBlacklist).toHaveBeenCalledWith({ tags: ['gore', 'cat'] });

  mocks.choose.mockResolvedValueOnce('subscribe');
  expect(await chooseTag('wolf', 'artist', search)).toBeNull();
  expect(mocks.addTag).toHaveBeenCalledWith({ tag: 'wolf', artist: true });
});
