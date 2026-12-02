// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it } from 'vitest';

import { layerTags, NeighbourThumb, postLayerMedia } from './postLayer';

import type { ExplorePost } from '@/api';
import type { NeighbourPreview } from '@/stores/exploreUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const post = (extra: Partial<ExplorePost> = {}) =>
  ({ fileUrl: 'https://cdn.test/a.webm', previewUrl: 'https://cdn.test/a.jpg', width: 16, height: 9, tags: [], siteName: 'e621', ...extra }) as unknown as ExplorePost;
const preview = { previewUrl: null, width: null, height: null } as unknown as NeighbourPreview;

it('judges a neighbour by its own file and the open post by what it resolved', () => {
  expect(postLayerMedia(post(), null)).toEqual({
    isVideo: true,
    width: 16,
    height: 9,
    poster: expect.stringContaining('https://cdn.test/a.jpg') as unknown
  });
  expect(postLayerMedia(post(), false).isVideo).toBe(false);
  expect(postLayerMedia(preview, null)).toEqual({ isVideo: false, width: null, height: null, poster: null });
});

it('groups a full neighbour’s tags and gives a bare preview none', () => {
  expect(layerTags(preview, 'e621')).toEqual([]);
  const groups = layerTags(post({ tags: [{ tag: 'cat', category: 'general' }] }), 'e621');
  expect(groups.flatMap((group) => group.tags.map((entry) => entry.tag))).toEqual(['cat']);
});

it('draws a thumbnail only when the neighbour has one', () => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(<NeighbourThumb url={null} />));
  expect(container.childElementCount).toBe(0);
  act(() => root?.render(<NeighbourThumb url="https://cdn.test/a.jpg" />));
  expect(container.querySelector('img')?.getAttribute('referrerpolicy')).toBe('origin');
});
