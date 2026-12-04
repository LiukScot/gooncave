import { useMemo } from 'react';

import type { GalleryRequest } from './galleryFetch';
import { buildGalleryCacheKey, mediaFilter } from './galleryList';

import { applyBlacklistToQuery } from '@/features/settings/blacklist';
import { useBlacklistSettings } from '@/hooks/settings';
import { useOnline } from '@/lib/online';
import { useGalleryUiStore } from '@/stores/galleryUiStore';

/**
 * What the Gallery is asked to show: the sort, search and filters the reader chose, and the
 * request and cache key they make. `request` is null when photos and videos are both off, since
 * no request can ask for nothing; `ready` is false until the blacklist is known.
 */
export function useGalleryQuery() {
  const blacklist = useBlacklistSettings();
  const online = useOnline();
  const sort = useGalleryUiStore((state) => state.gallerySort);
  const filters = useGalleryUiStore((state) => state.galleryFilters);
  const randomSeed = useGalleryUiStore((state) => state.galleryRandomSeed);
  const tagInput = useGalleryUiStore((state) => state.galleryTagInput);
  const tagQuery = useGalleryUiStore((state) => state.galleryTagQuery);
  const setSort = useGalleryUiStore((state) => state.setGallerySort);
  const setFilters = useGalleryUiStore((state) => state.setGalleryFilters);
  const setRandomSeed = useGalleryUiStore((state) => state.setGalleryRandomSeed);
  const setTagInput = useGalleryUiStore((state) => state.setGalleryTagInput);
  const setTagQuery = useGalleryUiStore((state) => state.setGalleryTagQuery);
  // The blacklist rides along inside the tag query rather than filtering the
  // results here: the server already knows how to exclude terms, and going
  // through the query keeps `total` and the page cache honest.
  const searchTagQuery = useMemo(
    () => (blacklist.applyToGallery ? applyBlacklistToQuery(tagQuery, blacklist.tags) : tagQuery),
    [blacklist.applyToGallery, blacklist.tags, tagQuery]
  );
  const media = mediaFilter(filters);
  const location = filters.downloaded || !online ? 'LOCAL' : undefined;
  const filterKey = `${media}:${location ?? 'ALL'}`;
  const cacheKey = buildGalleryCacheKey({ sort, tagQuery: searchTagQuery, randomSeed, filterKey });
  const request = useMemo<Omit<GalleryRequest, 'signal'> | null>(
    () =>
      media === 'NONE'
        ? null
        : {
            sort,
            tagQuery: searchTagQuery,
            seed: sort === 'random' ? randomSeed : undefined,
            mediaType: media === 'ALL' ? undefined : media,
            location
          },
    [location, media, randomSeed, searchTagQuery, sort]
  );
  return {
    ready: blacklist.loaded,
    sort,
    filters,
    tagInput,
    tagQuery,
    location,
    filterKey,
    cacheKey,
    request,
    setSort,
    setFilters,
    setRandomSeed,
    setTagInput,
    setTagQuery
  };
}
