import React from 'react';

import { groupPostTags } from './ExploreDetailParts';
import { cssImageUrl, isVideoUrl } from './exploreMedia';
import { RemoteImage } from './RemoteImage';

import type { ExplorePost } from '@/api';
import type { LayerMedia } from '@/features/file-detail/detailLayer';
import type { NeighbourPreview } from '@/stores/exploreUiStore';

/**
 * The media of a detail layer for a post or a neighbour's preview. `openIsVideo` is what the open
 * post already resolved (its full file may differ from the grid's link); null for a neighbour,
 * which is judged by its own file link and is never a video when only its preview is known.
 */
export const postLayerMedia = (
  layer: ExplorePost | NeighbourPreview,
  openIsVideo: boolean | null
): LayerMedia => ({
  isVideo: openIsVideo ?? ('fileUrl' in layer && isVideoUrl(layer.fileUrl)),
  width: layer.width,
  height: layer.height,
  poster: layer.previewUrl ? cssImageUrl(layer.previewUrl) : null
});

/** A neighbour's tags by category; a preview without tags has none to show. */
export const layerTags = (layer: ExplorePost | NeighbourPreview, siteName: string) =>
  'tags' in layer ? groupPostTags(layer.tags, siteName) : [];

/**
 * A neighbour's thumbnail only: a neighbour is off-screen until the gesture starts, and pulling
 * three full files per open post is what the gallery already refuses to do.
 */
export function NeighbourThumb({ url }: { url: string | null | undefined }): React.ReactElement | null {
  if (!url) return null;
  return (
    <RemoteImage
      src={url}
      alt=""
      className="file-detail-media"
      decoding="async"
      referrerPolicy="origin"
      fallback={null}
    />
  );
}
