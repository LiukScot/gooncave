import { useEffect, useRef, useState } from 'react';

import { loadFurAffinityGridPreview } from './explorePostDetails';

import type { ExplorePost } from '@/api';
import { THUMB_SIZE } from '@/features/library/masonry';
import { useAppMenuStore } from '@/stores/appMenuStore';

/** FurAffinity's full file, read once the card finds its thumbnail too small for the tile. */
export function useFullPreview(post: ExplorePost, postKey: string) {
  const [needsFullPreviewKey, setNeedsFullPreviewKey] = useState<string | null>(null);
  const [resolvedPreview, setResolvedPreview] = useState<{
    postKey: string;
    fileUrl: string;
  } | null>(null);
  useEffect(() => {
    if (post.engine !== 'furaffinity' || post.fileUrl || needsFullPreviewKey !== postKey) return;
    const controller = new AbortController();
    let current = true;
    loadFurAffinityGridPreview({ siteId: post.siteId, remoteId: post.remoteId }, controller.signal)
      .then((fileUrl) => {
        if (current && fileUrl) setResolvedPreview({ postKey, fileUrl });
      })
      .catch((error: unknown) => {
        const message = error instanceof Error ? error.message : String(error);
        console.warn(`[explore] FurAffinity preview resolution failed for ${post.remoteId}: ${message}`);
      });
    return () => {
      current = false;
      controller.abort();
    };
  }, [needsFullPreviewKey, post.engine, post.fileUrl, post.siteId, post.remoteId, postKey]);
  return {
    resolvedUrl: resolvedPreview?.postKey === postKey ? resolvedPreview.fileUrl : null,
    requestFullPreview: () => setNeedsFullPreviewKey(postKey)
  };
}

/**
 * What a card does as it scrolls in and out of view: a video far off pauses and stops, an
 * animated GIF off screen shows its still, and a card more than a screen away gives its media
 * back and holds its height with an empty box. `postKey` names the post the card shows.
 */
export function useCardVisibility({
  postKey,
  isVideo,
  animatedGif
}: {
  postKey: string;
  isVideo: boolean;
  animatedGif: boolean;
}) {
  const [playingVideoKey, setPlayingVideoKey] = useState<string | null>(null);
  const [animatedGifVisible, setAnimatedGifVisible] = useState(true);
  // The height a card far from the viewport keeps once it has released its media,
  // and keeps on its way back until the picture has loaded again.
  const [heldHeight, setHeldHeight] = useState<{ height: number; away: boolean } | null>(null);
  const cardFaceRef = useRef<HTMLDivElement>(null);
  const inlineVideoRef = useRef<HTMLVideoElement>(null);
  const isPlayingVideo = isVideo && playingVideoKey === postKey;
  useEffect(() => {
    const cardFace = cardFaceRef.current;
    const video = inlineVideoRef.current;
    if (!cardFace || (!isPlayingVideo && !animatedGif)) return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        // The open menu pushes cards off screen; the reader has not left them.
        if (useAppMenuStore.getState().open) return;
        if (!entry.isIntersecting) video?.pause();
        if (animatedGif) setAnimatedGifVisible(entry.isIntersecting);
      },
      {
        rootMargin: `${cardFace.getBoundingClientRect().height || THUMB_SIZE}px 0px`
      }
    );
    observer.observe(cardFace);
    return () => observer.disconnect();
  }, [animatedGif, isPlayingVideo, postKey]);
  // A decoded sample is megabytes; a long feed keeps hundreds of cards, so cards more than a
  // screen away give their media back and hold their height with an empty box.
  useEffect(() => {
    const cardFace = cardFaceRef.current;
    if (!cardFace) return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        // A grid hidden under an open post has no size; its cards keep their media.
        if (entry.boundingClientRect.height === 0) return;
        if (useAppMenuStore.getState().open) return;
        if (!entry.isIntersecting) setPlayingVideoKey(null);
        const height = entry.boundingClientRect.height;
        setHeldHeight((held) =>
          !entry.isIntersecting ? { height, away: true } : held?.away ? { ...held, away: false } : held
        );
      },
      { rootMargin: `${window.innerHeight}px 0px` }
    );
    observer.observe(cardFace);
    return () => observer.disconnect();
  }, []);
  return {
    cardFaceRef,
    inlineVideoRef,
    isPlayingVideo,
    playVideo: () => setPlayingVideoKey(postKey),
    animatedGifVisible,
    heldHeight,
    setHeldHeight
  };
}
