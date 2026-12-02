import type { CSSProperties } from 'react';

import { API_BASE, type FileItem } from '@/api';

/** The open file's panel, or a neighbour's inert preview on either side. */
export const layerClass = (file: FileItem, direction: 'prev' | 'next' | null) => {
  const place = direction === null
    ? 'file-detail-panel-current'
    : `file-detail-panel-preview file-detail-panel-${direction}`;
  const preview = direction === null ? '' : ' file-detail-preview-shell';
  const video = file.mediaType === 'VIDEO' ? ' is-video' : '';
  return `file-detail-panel ${place} file-detail-layer${preview} text-foreground${video}`;
};

/** The media box's state classes; only the open file can be fullscreen, zoomed or measured. */
export const mediaWrapClass = (
  file: FileItem,
  state: { active: boolean; fullscreen: boolean; zoomed: boolean; shapeLoaded: boolean }
) => {
  const classes = ['file-detail-media-wrap'];
  if (state.active && state.fullscreen) classes.push('is-fullscreen');
  if (state.active && state.zoomed) classes.push('is-zoomed');
  if (state.active && state.shapeLoaded && file.mediaType !== 'VIDEO') classes.push('is-media-loaded');
  if (!(file.width && file.height)) classes.push('is-shape-guessed');
  return classes.join(' ');
};

/**
 * The media box's variables. `open` is the open file's zoom and measured shape, null for a
 * neighbour. The box takes the file's real shape before the original decodes: a fixed
 * min-height reserves the wrong shape, so the picture would visibly resize once it loads.
 */
export const mediaWrapStyle = (
  file: FileItem,
  open: { zoom: string | undefined; aspect: string | null } | null
) =>
  ({
    '--file-detail-zoom': open?.zoom || 'none',
    // Stand-in while the original decodes; the preview panels already put this thumbnail in cache.
    '--file-detail-poster': file.thumbUrl ? `url("${encodeURI(`${API_BASE}${file.thumbUrl}`)}")` : 'none',
    '--file-detail-aspect': open?.aspect || (file.width && file.height ? `${file.width} / ${file.height}` : '4 / 3')
  }) as CSSProperties;
