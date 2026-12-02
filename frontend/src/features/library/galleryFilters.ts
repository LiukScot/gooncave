import type { GallerySort } from './GalleryView';
import { tagFilters } from './tagInputTokens';


import type { ActiveFilter, FilterChip } from '@/features/shell/SearchPanel';

export type GalleryMedia = 'all' | 'photos' | 'videos' | 'none';

export const SORT_LABELS: Record<GallerySort, string> = {
  rated: 'Most stars',
  mtime_desc: 'Newest',
  mtime_asc: 'Oldest',
  random: 'Random'
};

const DEFAULT_SORT: GallerySort = 'mtime_desc';

type Filters = { photos: boolean; videos: boolean; downloaded: boolean };

const mediaOf = (filters: Filters): GalleryMedia => {
  if (filters.photos && filters.videos) return 'all';
  if (filters.photos) return 'photos';
  if (filters.videos) return 'videos';
  return 'none';
};

const MEDIA_LABELS: Record<Exclude<GalleryMedia, 'all'>, string> = {
  photos: 'Photos only',
  videos: 'Videos only',
  none: 'No photos or videos'
};

/**
 * The chips under the gallery search. `narrowed` are the ones that hide files and can be
 * cleared; `filters` adds the forced Downloaded chip offline and the order, which only
 * clears back to Newest.
 */
export function galleryFilterChips({
  filters,
  sort,
  query,
  online,
  onSearch,
  onFilterChange,
  onSortChange
}: {
  filters: Filters;
  sort: GallerySort;
  query: string;
  online: boolean;
  onSearch: (query: string) => void;
  onFilterChange: (patch: Partial<Filters>) => void;
  onSortChange: (sort: GallerySort) => void;
}) {
  const media = mediaOf(filters);
  const narrowed: ActiveFilter[] = [...tagFilters(query, onSearch)];
  if (media !== 'all') {
    narrowed.push({ key: 'media', label: MEDIA_LABELS[media], clear: () => onFilterChange({ photos: true, videos: true }) });
  }
  if (filters.downloaded && online) {
    narrowed.push({ key: 'downloaded', label: 'Downloaded only', clear: () => onFilterChange({ downloaded: false }) });
  }
  const chips: FilterChip[] = [
    ...narrowed,
    // Offline it cannot be turned off, so its chip has nothing to undo.
    ...(online ? [] : [{ key: 'downloaded', label: 'Downloaded only' }]),
    {
      key: 'order',
      label: `Order: ${SORT_LABELS[sort]}`,
      clear: sort === DEFAULT_SORT ? undefined : () => onSortChange(DEFAULT_SORT)
    }
  ];
  return { media, narrowed, filters: chips };
}
