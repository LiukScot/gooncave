// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useFullPreview } from './useCardVisibility';

import type { ExplorePost } from '@/api';

const load = vi.fn();
vi.mock('./explorePostDetails', () => ({ loadFurAffinityGridPreview: (...args: unknown[]) => load(...args) }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const mount = (post: ExplorePost) => {
  let latest!: ReturnType<typeof useFullPreview>;
  function Probe() {
    latest = useFullPreview(post, `${post.siteId}:${post.remoteId}`);
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  return () => latest;
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.clearAllMocks();
});

const fa = { siteId: 'fa', remoteId: '9', engine: 'furaffinity', fileUrl: null } as unknown as ExplorePost;

it('reads the full FurAffinity file only once the card asks for it', async () => {
  load.mockResolvedValue('/explore/media/full.png');
  const preview = mount(fa);
  expect(load).not.toHaveBeenCalled();
  await act(async () => preview().requestFullPreview());
  expect(load).toHaveBeenCalledWith({ siteId: 'fa', remoteId: '9' }, expect.any(AbortSignal));
  expect(preview().resolvedUrl).toBe('/explore/media/full.png');
});

it('keeps the thumbnail when the full file cannot be read', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  load.mockRejectedValue(new Error('offline'));
  const preview = mount(fa);
  await act(async () => preview().requestFullPreview());
  expect(preview().resolvedUrl).toBeNull();
  expect(warn).toHaveBeenCalledWith(expect.stringContaining('offline'));
});

it('never asks for other sites', async () => {
  const preview = mount({ ...fa, engine: 'e621' } as ExplorePost);
  await act(async () => preview().requestFullPreview());
  expect(load).not.toHaveBeenCalled();
});
