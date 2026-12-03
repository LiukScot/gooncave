// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useGalleryQuery } from './useGalleryQuery';

import { useGalleryUiStore } from '@/stores/galleryUiStore';

const settings = vi.hoisted(() => ({
  blacklist: { tags: [] as string[], applyToGallery: false, loaded: true },
  online: true
}));
vi.mock('@/hooks/settings', () => ({ useBlacklistSettings: () => settings.blacklist }));
vi.mock('@/lib/online', () => ({ useOnline: () => settings.online }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
const initial = useGalleryUiStore.getState();

const mount = () => {
  let latest!: ReturnType<typeof useGalleryQuery>;
  function Probe() {
    latest = useGalleryQuery();
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  return () => latest;
};

beforeEach(() => {
  useGalleryUiStore.setState({
    gallerySort: 'mtime_desc',
    galleryFilters: { photos: true, videos: true, downloaded: false },
    galleryRandomSeed: 'seed-1',
    galleryTagQuery: 'cat'
  });
  settings.blacklist = { tags: [], applyToGallery: false, loaded: true };
  settings.online = true;
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  useGalleryUiStore.setState(initial, true);
});

it('asks for every file of the search, with no seed outside the random order', () => {
  const query = mount();
  expect(query().request).toEqual({
    sort: 'mtime_desc',
    tagQuery: 'cat',
    seed: undefined,
    mediaType: undefined,
    location: undefined
  });
  expect(query().filterKey).toBe('ALL:ALL');
});

it('sends the random seed and the one media type left on', () => {
  useGalleryUiStore.setState({
    gallerySort: 'random',
    galleryFilters: { photos: false, videos: true, downloaded: false }
  });
  const query = mount();
  expect(query().request).toMatchObject({ seed: 'seed-1', mediaType: 'VIDEO' });
});

it('asks nothing when photos and videos are both off', () => {
  useGalleryUiStore.setState({ galleryFilters: { photos: false, videos: false, downloaded: false } });
  expect(mount()().request).toBeNull();
});

it('keeps to files on this device when offline or asked to', () => {
  settings.online = false;
  const query = mount();
  expect(query().request?.location).toBe('LOCAL');
  expect(query().filterKey).toBe('ALL:LOCAL');
});

it('excludes the blacklist through the query, and gives each search its own cache key', () => {
  settings.blacklist = { tags: ['gore'], applyToGallery: true, loaded: false };
  const query = mount();
  expect(query().request?.tagQuery).toBe('cat -gore');
  expect(query().ready).toBe(false);
  const before = query().cacheKey;
  act(() => query().setTagQuery('dog'));
  expect(query().cacheKey).not.toBe(before);
});
