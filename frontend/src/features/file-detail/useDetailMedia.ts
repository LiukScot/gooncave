import { useFullscreenFlip } from './fullscreenFlip';
import { useDoubleTapFullscreen } from './useDoubleTapFullscreen';
import { useFullscreenPull } from './useFullscreenPull';
import { useLoadedMediaShape } from './useLoadedMediaShape';
import { useMediaZoom } from './useMediaZoom';
import { useTouchOverlay } from './useTouchOverlay';

import { useExtraSettings } from '@/hooks/settings';

/**
 * The gestures on an open item's media, shared by a Gallery file and an Explore post: pinch
 * and wheel zoom, the measured shape, pull and double tap into fullscreen, and the overlay
 * that hides the controls. `itemKey` names the open item; a new one resets zoom and shape.
 */
export function useDetailMedia({
  itemKey,
  fullscreen,
  toggleFullscreen
}: {
  itemKey: string;
  fullscreen: boolean;
  toggleFullscreen: () => void;
}) {
  const zoom = useMediaZoom(fullscreen, itemKey);
  const mediaShape = useLoadedMediaShape(itemKey);
  const { doubleTap: doubleTapAction, pullFullscreen } = useExtraSettings();
  useFullscreenPull({
    wrapRef: zoom.wrapRef,
    enabled: pullFullscreen,
    fullscreen,
    zoomed: zoom.zoomed,
    itemKey,
    // The pull always asks for the other state, so a toggle is the same change.
    onChange: toggleFullscreen
  });
  // After the drag above: it puts the picture back in place before this measures it.
  useFullscreenFlip(fullscreen);
  const doubleTap = useDoubleTapFullscreen({
    action: doubleTapAction,
    fullscreen,
    zoom,
    toggle: toggleFullscreen
  });
  const overlay = useTouchOverlay(`${itemKey}:${fullscreen}`);
  return { zoom, mediaShape, doubleTap, overlay };
}
