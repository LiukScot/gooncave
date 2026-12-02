import { useCallback, useState } from 'react';

import { MIN_COLUMNS, THUMB_SIZE } from '@/features/library/masonry';

/** Same measurement the gallery uses, so both grids break at the same widths. */
export function useColumnCount(maxGridColumns: number) {
  const [columnCount, setColumnCount] = useState(MIN_COLUMNS);
  const measureRef = useCallback((element: HTMLDivElement | null) => {
    if (!element) return;
    const measure = (width: number) => {
      // Hidden under an open post the grid is 0 wide; its columns must stay as they are, or every
      // card moves to another column, and mounts again, on the way back.
      if (width === 0) return;
      const available = Math.max(MIN_COLUMNS, Math.floor(width / THUMB_SIZE));
      setColumnCount(maxGridColumns > 0 ? Math.min(available, maxGridColumns) : available);
    };
    measure(element.getBoundingClientRect().width);
    const observer = new ResizeObserver(([entry]) =>
      measure(entry.contentRect.width)
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [maxGridColumns]);
  return [columnCount, measureRef] as const;
}
