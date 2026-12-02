import { observeWindowOffset, useWindowVirtualizer } from '@tanstack/react-virtual';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { cardRatio, GalleryCard } from './GalleryCard';
import { stackGalleryFiles } from './galleryDuplicateStacks';
import { useGalleryAnchor } from './useGalleryAnchor';

import type { BooruSite, DuplicateGroup, FileItem } from '@/api';
import { MIN_COLUMNS, THUMB_SIZE } from '@/features/library/masonry';
import { SelectionLayer } from '@/features/selection/SelectionLayer';

const EMPTY_DUPLICATE_GROUPS: DuplicateGroup[] = [];
const EMPTY_SOURCE_SITES: BooruSite[] = [];

type MasonryMetrics = {
  columns: number;
  columnWidth: number;
  gap: number;
  scrollMargin: number;
};

const initialMetrics: MasonryMetrics = {
  columns: MIN_COLUMNS,
  columnWidth: THUMB_SIZE,
  gap: 0,
  scrollMargin: 0
};

function useMasonryMetrics(maxGridColumns: number) {
  const [metrics, setMetrics] = useState(initialMetrics);
  const measureRef = useCallback((element: HTMLDivElement | null) => {
    if (!element) return;
    const measure = () => {
      const width = element.getBoundingClientRect().width;
      // A grid hidden under an open file has no width; it keeps its layout for the return.
      if (width === 0) return;
      const availableColumns = Math.max(
        MIN_COLUMNS,
        Math.floor(width / THUMB_SIZE)
      );
      const columns = maxGridColumns > 0
        ? Math.min(availableColumns, maxGridColumns)
        : availableColumns;
      const gap = Number.parseFloat(getComputedStyle(element).columnGap) || 0;
      const columnWidth = Math.max(
        0,
        (width - gap * (columns - 1)) / columns
      );
      const scrollMargin = element.getBoundingClientRect().top + window.scrollY;
      setMetrics((current) => {
        if (
          current.columns === columns &&
          current.columnWidth === columnWidth &&
          current.gap === gap &&
          current.scrollMargin === scrollMargin
        ) {
          return current;
        }
        return { columns, columnWidth, gap, scrollMargin };
      });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [maxGridColumns]);
  return [metrics, measureRef] as const;
}

export function VirtualGalleryMasonry({
  selected,
  gridProps,
  files,
  duplicateGroups = EMPTY_DUPLICATE_GROUPS,
  sourceSites = EMPTY_SOURCE_SITES,
  starsEnabled,
  maxGridColumns = 0,
  openFileId = null,
  location,
  filesLocation,
  hasMore = false,
  onLoadMore,
  onFileOpen,
  onGiveStar
}: {
  /** Selection mode (`useGridSelection`): the selected tiles, by anchor file id. */
  selected?: ReadonlySet<string>;
  gridProps?: React.HTMLAttributes<HTMLDivElement>;
  files: FileItem[];
  duplicateGroups?: DuplicateGroup[];
  sourceSites?: BooruSite[];
  starsEnabled: boolean;
  maxGridColumns?: number;
  openFileId?: string | null;
  location?: string;
  filesLocation?: string;
  hasMore?: boolean;
  onLoadMore?: () => void;
  onFileOpen: (file: FileItem) => void;
  onGiveStar: (fileId: string) => Promise<void>;
}) {
  const [metrics, masonryRef] = useMasonryMetrics(maxGridColumns);
  const stacks = useMemo(
    () => stackGalleryFiles(files, duplicateGroups),
    [files, duplicateGroups]
  );
  const getItemKey = useCallback((index: number) => stacks[index].anchor.id, [stacks]);
  const estimateSize = useCallback(
    (index: number) => metrics.columnWidth / cardRatio(stacks[index].anchor),
    [stacks, metrics.columnWidth]
  );
  const masonryElement = useRef<HTMLDivElement | null>(null);
  // Stable, so a render (one per scroll frame) does not rebuild the size observer.
  const setMasonryElement = useCallback(
    (element: HTMLDivElement | null) => {
      masonryElement.current = element;
      return masonryRef(element);
    },
    [masonryRef]
  );
  const virtualizer = useWindowVirtualizer({
    // The window scrolls the open file meanwhile; following it would swap the hidden tiles.
    observeElementOffset: (instance, callback) =>
      observeWindowOffset(instance, (offset, isScrolling) => {
        if (masonryElement.current?.getClientRects().length !== 0) {
          callback(offset, isScrolling);
        }
      }),
    count: stacks.length,
    lanes: metrics.columns,
    gap: metrics.gap,
    scrollMargin: metrics.scrollMargin,
    getItemKey,
    estimateSize,
    overscan: metrics.columns * 2
  });
  useEffect(() => {
    virtualizer.measure();
  }, [metrics.columnWidth, virtualizer]);
  useGalleryAnchor({
    virtualizer,
    stacks,
    scrollMargin: metrics.scrollMargin,
    openFileId,
    location,
    filesLocation,
    hasMore,
    onLoadMore,
    masonryElement
  });

  const virtualItems = virtualizer.getVirtualItems();

  return (
    <div
      {...gridProps}
      className="gallery-masonry is-virtual"
      ref={setMasonryElement}
      style={{ height: virtualizer.getTotalSize() }}
    >
      {selected ? <SelectionLayer selected={selected} /> : null}
      {virtualItems.map((item) => {
        const stack = stacks[item.index];
        return (
          <div
            key={item.key}
            data-index={item.index}
            className="gallery-masonry-item"
            style={{
              width: metrics.columnWidth,
              transform: `translate(${item.lane * (metrics.columnWidth + metrics.gap)}px, ${item.start - metrics.scrollMargin}px)`
            }}
          >
            <GalleryCard
              key={stack.anchor.id}
              stack={stack}
              selected={selected?.has(stack.anchor.id) ?? false}
              sourceSites={sourceSites}
              starsEnabled={starsEnabled}
              onFileOpen={onFileOpen}
              onGiveStar={onGiveStar}
            />
          </div>
        );
      })}
    </div>
  );
}
