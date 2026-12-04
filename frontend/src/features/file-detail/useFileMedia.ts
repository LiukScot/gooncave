import { createElement, useCallback, type MutableRefObject, type ReactNode, type SyntheticEvent } from 'react';

import { OriginalMedia } from './OriginalMedia';
import { restartVideoLoop, rewindVideoBeforeEnd } from './videoLoop';
import { VideoPlayer } from './VideoPlayer';
import { readVideoSound, writeVideoSound } from './videoVolume';

import { API_BASE, type FileItem } from '@/api';

/**
 * Draws the open file's original. Keyed by file id so React remounts the element instead of
 * swapping src on the existing one: a reused <img>/<video> keeps painting the previous frame until
 * the new file decodes, which reads as the old image flashing back after a swipe. The wrap shows
 * the (already cached) thumbnail underneath while the original loads.
 */
export function useFileMedia(videoSkipSeconds: number, currentVideoRef: MutableRefObject<HTMLVideoElement | null>) {
  return useCallback((file: FileItem): ReactNode => {
    const src = `${API_BASE}/files/${file.id}/content`;
    const render = ({ key, onError }: { key: number; onError: () => void }) => file.mediaType === 'VIDEO'
      ? createElement(VideoPlayer, {
        key,
        onError,
        // `volume` is a DOM property, not an attribute, so React cannot set it declaratively. The
        // element is keyed by file id, so every opened video picks up the level last left.
        ref: (element: HTMLVideoElement | null) => {
          // Only the current panel renders a <video>; the neighbours are thumbnails.
          currentVideoRef.current = element;
          if (!element) return;
          const sound = readVideoSound();
          element.volume = sound.volume;
          element.muted = sound.muted;
        },
        onVolumeChange: (event: SyntheticEvent<HTMLVideoElement>) => {
          const { volume, muted } = event.currentTarget;
          writeVideoSound({ volume, muted });
        },
        onTimeUpdate: (event: SyntheticEvent<HTMLVideoElement>) => rewindVideoBeforeEnd(event.currentTarget),
        onEnded: (event: SyntheticEvent<HTMLVideoElement>) => restartVideoLoop(event.currentTarget),
        src,
        skipSeconds: videoSkipSeconds,
        playsInline: true,
        preload: 'metadata',
        className: 'file-detail-media'
      })
      : createElement('img', { key, onError, src, alt: file.path, className: 'file-detail-media' });
    return createElement(OriginalMedia, { key: file.id, fileId: file.id, render });
  }, [currentVideoRef, videoSkipSeconds]);
}
