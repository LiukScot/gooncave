import { describe, expect, it } from 'vitest';

import {
  GALLERY_CACHED_LISTS,
  GALLERY_MAX_LIMIT,
  GALLERY_PAGE_SIZE,
  rememberGalleryList,
  resetFetchLimit,
  mergeGalleryRefresh,
  pageWindow
} from './galleryPaging';

describe('rememberGalleryList', () => {
  it('keeps only the most recently loaded lists', () => {
    const cache = new Map<string, number>();
    for (let i = 0; i <= GALLERY_CACHED_LISTS; i += 1) rememberGalleryList(cache, `search ${i}`, i);
    rememberGalleryList(cache, 'search 1', 1);
    rememberGalleryList(cache, 'one more', -1);
    expect(cache.size).toBe(GALLERY_CACHED_LISTS);
    expect(cache.has('search 0')).toBe(false);
    expect(cache.has('search 2')).toBe(false);
    expect(cache.has('search 1')).toBe(true);
  });
});

describe('resetFetchLimit', () => {
  it('keeps visible files in place, updates them, removes deleted ones and appends new files after them', () => {
    expect(mergeGalleryRefresh(
      [{ id: 'a', score: 0 }, { id: 'deleted', score: 0 }, { id: 'b', score: 0 }],
      [{ id: 'b', score: 1 }, { id: 'a', score: 2 }, { id: 'new', score: 0 }]
    )).toEqual([{ id: 'a', score: 2 }, { id: 'b', score: 1 }, { id: 'new', score: 0 }]);
  });

  it('holds back a new file that belongs among the loaded ones, so it never lands far from its place', () => {
    // Three photos added together, synced while the reader was further down the gallery.
    expect(mergeGalleryRefresh(
      [{ id: 'a' }, { id: 'b' }, { id: 'c' }],
      [{ id: 'photo1' }, { id: 'a' }, { id: 'photo2' }, { id: 'b' }, { id: 'c' }, { id: 'older' }]
    )).toEqual([{ id: 'a' }, { id: 'b' }, { id: 'c' }, { id: 'older' }]);
  });
  it('asks for one page when nothing is cached', () => {
    expect(resetFetchLimit(0)).toBe(GALLERY_PAGE_SIZE);
  });

  it('asks for one page when the cached list never left the first', () => {
    expect(resetFetchLimit(1)).toBe(GALLERY_PAGE_SIZE);
    expect(resetFetchLimit(GALLERY_PAGE_SIZE)).toBe(GALLERY_PAGE_SIZE);
  });

  it('asks back to the depth the cached list reached', () => {
    expect(resetFetchLimit(GALLERY_PAGE_SIZE + 1)).toBe(GALLERY_PAGE_SIZE + 1);
    expect(resetFetchLimit(600)).toBe(600);
  });

  it('stops at the ceiling the backend enforces', () => {
    expect(resetFetchLimit(GALLERY_MAX_LIMIT + 1)).toBe(GALLERY_MAX_LIMIT);
    expect(resetFetchLimit(50_000)).toBe(GALLERY_MAX_LIMIT);
  });

  it('falls back to one page for a nonsense offset', () => {
    expect(resetFetchLimit(Number.NaN)).toBe(GALLERY_PAGE_SIZE);
    expect(resetFetchLimit(-1)).toBe(GALLERY_PAGE_SIZE);
  });
});

describe('pageWindow', () => {
  it('starts a reset from the top, as deep as the kept list went', () => {
    expect(pageWindow(true, { cachedOffset: 600, loadedOffset: 900, hidden: 3 })).toEqual({ offset: 0, limit: 600 });
  });

  it('starts a next page after the loaded files, back by the hidden ones', () => {
    expect(pageWindow(false, { cachedOffset: 0, loadedOffset: 400, hidden: 3 })).toEqual({
      offset: 397,
      limit: GALLERY_PAGE_SIZE
    });
    expect(pageWindow(false, { cachedOffset: 0, loadedOffset: 1, hidden: 3 }).offset).toBe(0);
  });
});
