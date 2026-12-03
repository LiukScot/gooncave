import { expect, it, vi } from 'vitest';

import { galleryFilterChips } from './galleryFilters';

const chips = (overrides: Partial<Parameters<typeof galleryFilterChips>[0]> = {}) =>
  galleryFilterChips({
    filters: { photos: true, videos: true, downloaded: false },
    sort: 'mtime_desc',
    query: '',
    online: true,
    onSearch: vi.fn(),
    onFilterChange: vi.fn(),
    onSortChange: vi.fn(),
    ...overrides
  });

it('shows only the order, uncleared, for the whole gallery in its default order', () => {
  const { media, narrowed, filters } = chips();
  expect(media).toBe('all');
  expect(narrowed).toEqual([]);
  expect(filters).toEqual([{ key: 'order', label: 'Order: Newest', clear: undefined }]);
});

it('clears another order back to Newest', () => {
  const onSortChange = vi.fn();
  const order = chips({ sort: 'random', onSortChange }).filters.at(-1);
  expect(order?.label).toBe('Order: Random');
  order?.clear?.();
  expect(onSortChange).toHaveBeenCalledWith('mtime_desc');
});

it('forces a Downloaded chip offline that cannot be cleared', () => {
  const { narrowed, filters } = chips({ online: false, filters: { photos: true, videos: false, downloaded: true } });
  expect(narrowed.map((chip) => chip.key)).toEqual(['media']);
  expect(filters.find((chip) => chip.key === 'downloaded')).toEqual({ key: 'downloaded', label: 'Downloaded only' });
});
