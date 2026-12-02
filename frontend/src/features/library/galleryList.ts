import { mergeGalleryRefresh } from './galleryPaging';
import type { GallerySort } from './GalleryView';

import type { FileItem } from '@/api';

/** A list as the server gave it. Files hidden after a delete stay in it, so undo needs no refetch. */
export type GalleryList = { files: FileItem[]; total: number; offset: number; hasMore: boolean };

export const EMPTY_LIST: GalleryList = { files: [], total: 0, offset: 0, hasMore: false };

export const withoutFiles = (list: GalleryList, gone: ReadonlySet<string>): GalleryList => {
  const files = list.files.filter((file) => !gone.has(file.id));
  const removed = list.files.length - files.length;
  return { ...list, files, total: list.total - removed, offset: list.offset - removed };
};

/**
 * A random order is as cacheable as any other because the seed is part of
 * the key: a new seed is a different key, never a stale hit. Skipping the
 * cache here meant every return from the detail view refetched page 1 alone
 * and threw away everything scrolled past it (issue #304).
 */
export const buildGalleryCacheKey = ({
  sort,
  tagQuery,
  randomSeed,
  filterKey
}: {
  sort: GallerySort;
  tagQuery: string;
  randomSeed: string;
  filterKey: string;
}): string =>
  sort === 'random' ? `${sort}:${tagQuery}:${randomSeed}:${filterKey}` : `${sort}:${tagQuery}:${filterKey}`;

/** The media type the Photos and Videos switches ask for; NONE when both are off. */
export const mediaFilter = (filters: { photos: boolean; videos: boolean }) => {
  if (filters.photos && filters.videos) return 'ALL';
  if (filters.photos) return 'IMAGE';
  if (filters.videos) return 'VIDEO';
  return 'NONE';
};

/**
 * The list after a page arrives. A reset that keeps the order merges the fresh files into the
 * cached ones; otherwise the files not already in `base` go after it. `hidden` files still count
 * on the server until their delete is sent, so they do not end the list early.
 */
export function nextGalleryList({
  base,
  fresh,
  total,
  keepOrderOf,
  hidden
}: {
  base: GalleryList;
  fresh: FileItem[];
  total: number;
  keepOrderOf: GalleryList | null;
  hidden: number;
}): GalleryList {
  const loadedIds = new Set(base.files.map((file) => file.id));
  const newFiles = fresh.filter((file) => !loadedIds.has(file.id));
  const offset = base.offset + newFiles.length;
  return {
    files: keepOrderOf ? mergeGalleryRefresh(keepOrderOf.files, fresh) : [...base.files, ...newFiles],
    total,
    offset,
    hasMore: newFiles.length > 0 && offset - hidden < total
  };
}
