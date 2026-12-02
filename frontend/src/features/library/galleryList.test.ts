import { expect, it } from 'vitest';

import { buildGalleryCacheKey, mediaFilter, nextGalleryList, withoutFiles, type GalleryList } from './galleryList';

import type { FileItem } from '@/api';

const file = (id: string) => ({ id }) as FileItem;
const list = (ids: string[], total = ids.length): GalleryList => ({
  files: ids.map(file),
  total,
  offset: ids.length,
  hasMore: ids.length < total
});

it('leaves hidden files out and counts them off the total and the offset', () => {
  expect(withoutFiles(list(['a', 'b', 'c'], 10), new Set(['b']))).toEqual({
    files: [file('a'), file('c')],
    total: 9,
    offset: 2,
    hasMore: true
  });
});

it('keys a random order by its seed and every other order without it', () => {
  const key = { tagQuery: 'cat', randomSeed: 's1', filterKey: 'ALL:ALL' };
  expect(buildGalleryCacheKey({ sort: 'random', ...key })).toBe('random:cat:s1:ALL:ALL');
  expect(buildGalleryCacheKey({ sort: 'mtime_desc', ...key })).toBe('mtime_desc:cat:ALL:ALL');
});

it('asks for the media the switches leave on', () => {
  expect(mediaFilter({ photos: true, videos: true })).toBe('ALL');
  expect(mediaFilter({ photos: true, videos: false })).toBe('IMAGE');
  expect(mediaFilter({ photos: false, videos: true })).toBe('VIDEO');
  expect(mediaFilter({ photos: false, videos: false })).toBe('NONE');
});

it('appends only the files not loaded yet and stops when the server has no more', () => {
  const next = nextGalleryList({ base: list(['a', 'b'], 4), fresh: [file('b'), file('c')], total: 4, keepOrderOf: null, hidden: 0 });
  expect(next.files.map((f) => f.id)).toEqual(['a', 'b', 'c']);
  expect(next).toMatchObject({ offset: 3, hasMore: true });
  expect(nextGalleryList({ base: next, fresh: [file('c')], total: 4, keepOrderOf: null, hidden: 0 }).hasMore).toBe(false);
});

it('keeps asking while a hidden file the server deletes next still holds a place', () => {
  const next = nextGalleryList({ base: list(['a', 'b'], 3), fresh: [file('c')], total: 3, keepOrderOf: null, hidden: 1 });
  expect(next).toMatchObject({ offset: 3, hasMore: true });
});

it('keeps the cached order on a refresh that preserves it', () => {
  const next = nextGalleryList({
    base: list([]),
    fresh: [file('c'), file('a'), file('b')],
    total: 3,
    keepOrderOf: list(['a', 'b']),
    hidden: 0
  });
  expect(next.files.map((f) => f.id)).toEqual(['a', 'b']);
});
