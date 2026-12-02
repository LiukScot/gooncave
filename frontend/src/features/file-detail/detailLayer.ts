import type { CSSProperties } from 'react';

import { API_BASE, type FileItem } from '@/api';

/** What a detail layer needs to know about its media, whether a Gallery file or a remote post. */
export type LayerMedia = {
  isVideo: boolean;
  width?: number | null;
  height?: number | null;
  /** A CSS `url(...)` for the thumbnail shown while the original decodes, or null. */
  poster: string | null;
};

export const fileLayerMedia = (file: FileItem): LayerMedia => ({
  isVideo: file.mediaType === 'VIDEO',
  width: file.width,
  height: file.height,
  poster: file.thumbUrl ? `url("${encodeURI(`${API_BASE}${file.thumbUrl}`)}")` : null
});

/** The open item's panel, or a neighbour's inert preview on either side. */
export const layerClass = (media: LayerMedia, direction: 'prev' | 'next' | null) => {
  const place = direction === null
    ? 'file-detail-panel-current'
    : `file-detail-panel-preview file-detail-panel-${direction}`;
  const preview = direction === null ? '' : ' file-detail-preview-shell';
  const video = media.isVideo ? ' is-video' : '';
  return `file-detail-panel ${place} file-detail-layer${preview} text-foreground${video}`;
};

/** The media box's state classes; only the open item can be fullscreen, zoomed or measured. */
export const mediaWrapClass = (
  media: LayerMedia,
  state: { active: boolean; fullscreen: boolean; zoomed: boolean; shapeLoaded: boolean }
) => {
  const classes = ['file-detail-media-wrap'];
  if (state.active && state.fullscreen) classes.push('is-fullscreen');
  if (state.active && state.zoomed) classes.push('is-zoomed');
  if (state.active && state.shapeLoaded && !media.isVideo) classes.push('is-media-loaded');
  if (!(media.width && media.height)) classes.push('is-shape-guessed');
  return classes.join(' ');
};

/**
 * The media box's variables. `open` is the open item's zoom and measured shape, null for a
 * neighbour. The box takes the item's real shape before the original decodes: a fixed
 * min-height reserves the wrong shape, so the picture would visibly resize once it loads.
 */
export const mediaWrapStyle = (
  media: LayerMedia,
  open: { zoom: string | undefined; aspect: string | null } | null
) =>
  ({
    '--file-detail-zoom': open?.zoom || 'none',
    // Stand-in while the original decodes; the preview panels already put this thumbnail in cache.
    '--file-detail-poster': media.poster ?? 'none',
    '--file-detail-aspect': open?.aspect || (media.width && media.height ? `${media.width} / ${media.height}` : '4 / 3')
  }) as CSSProperties;
