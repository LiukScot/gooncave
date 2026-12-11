import { Check, Clock, CloudDownload, Images, Play, Star } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

import type { GalleryStack } from './galleryDuplicateStacks';
import { GallerySourceIconList } from './GallerySourceIcon';
import { gallerySourceIcons } from './gallerySourceIcons';
import { noPreviewReason } from './noPreview';

import type { BooruSite, FileItem } from '@/api';
import { API_BASE } from '@/api';
import { ThumbnailMotion } from '@/components/ThumbnailMotion';
import { formatStarCooldown } from '@/features/file-detail/star';
import { CardVideo } from '@/features/library/CardVideo';
import { THUMB_SIZE, tileRatio } from '@/features/library/masonry';
import { formatDuration } from '@/lib/format';
import { logDeveloper } from '@/lib/windowErrorLog';
import { useAppMenuStore } from '@/stores/appMenuStore';

const starCount = (stars: number) => `${stars} ${stars === 1 ? 'star' : 'stars'}`;

/** The ratio a tile is drawn and packed at. A file whose size is not known yet (a video before
 *  its probe) is a square: drawn at its thumbnail's own height, it would leave a hole under it
 *  the size of the space it was packed in. */
export const cardRatio = (file: FileItem): number =>
  (file.thumbUrl && file.width && file.height ? tileRatio(file.width / file.height) : null) ?? 1;

/** What a screen reader hears for a tile: the file, then what its chips show. */
export const cardLabel = (file: FileItem, starsEnabled: boolean): string =>
  [
    `Open ${file.path}${file.mediaType === 'VIDEO' ? ' (video)' : ''}`,
    starsEnabled && file.stars > 0 ? starCount(file.stars) : null,
    file.hasRelations ? 'has related posts' : null,
    file.locationType === 'REMOTE' ? 'not on this device' : null
  ]
    .filter(Boolean)
    .join(', ');

/** The time `nextStarAt` is compared with, moved on once when the cooldown ends. */
function useStarCooldown(nextStarAt: string | null): string | null {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!nextStarAt) return;
    setNow(Date.now());
    const remaining = Date.parse(nextStarAt) - Date.now();
    if (!Number.isFinite(remaining) || remaining <= 0) return;
    const timer = window.setTimeout(() => setNow(Date.now()), remaining);
    return () => window.clearTimeout(timer);
  }, [nextStarAt]);
  return formatStarCooldown(nextStarAt, now);
}

/**
 * The star count, a button that gives a star unless the file is cooling down from the last one.
 * `busy` belongs to the tile: the chip moves into the player row when the video starts.
 */
function StarChip({ file, busy, onGive }: { file: FileItem; busy: boolean; onGive: () => void }) {
  const cooldown = useStarCooldown(file.nextStarAt);
  return (
    <button
      type="button"
      data-test-id="card-star"
      className={`gallery-chip gallery-chip-bottom gallery-vote-button right-2${cooldown !== null ? ' is-voted' : ''}`}
      disabled={busy || cooldown !== null}
      aria-label={cooldown ? `Can get a star again in ${cooldown}; ${starCount(file.stars)}` : `Give a star; ${starCount(file.stars)}`}
      title={cooldown ? `Can get a star again in ${cooldown}` : 'Give a star'}
      onClick={() => {
        if (!busy && !cooldown) onGive();
      }}
    >
      {cooldown ? <Clock className="size-3" aria-hidden="true" /> : <Star className="size-3" aria-hidden="true" />}
      <span>{file.stars}</span>
    </button>
  );
}

/** The thumbnail, or why there is none. */
function CardPicture({ file, playing }: { file: FileItem; playing: boolean }) {
  if (!file.thumbUrl) {
    return (
      <div className="rounded flex items-center justify-center bg-background h-full">
        <span className="text-muted-foreground text-sm px-3 text-center">
          {noPreviewReason(file) ?? file.mediaType.toLowerCase()}
        </span>
      </div>
    );
  }
  return (
    <>
      <img
        src={`${API_BASE}${file.thumbUrl}`}
        alt={file.path}
        width={file.width ?? THUMB_SIZE}
        height={file.height ?? THUMB_SIZE}
        className="gallery-thumb-img rounded"
        // Only tiles near the screen exist; lazy loading on WebKit also waited for the
        // screen itself, so a fast scroll showed them filling in.
        decoding="async"
        fetchPriority="low"
        onLoad={(event) => event.currentTarget.classList.add('is-loaded')}
        // A broken picture still shows its name, so it stays visible too.
        onError={(event) => event.currentTarget.classList.add('is-loaded')}
      />
      {!playing ? <ThumbnailMotion poster={file.thumbUrl} providerGif={file.providerGif} /> : null}
    </>
  );
}

/** The top corner: whether the file is only elsewhere, and whether it has related posts. */
function CardBadges({ file }: { file: FileItem }) {
  const remote = file.locationType === 'REMOTE';
  if (!file.hasRelations && !remote) return null;
  return (
    <span className="gallery-chip right-2">
      {remote ? (
        <span data-test-id="card-remote" title="Not on this device: it loads when you open it">
          <CloudDownload className="size-3" aria-hidden="true" />
        </span>
      ) : null}
      {file.hasRelations ? (
        <span data-test-id="card-relations" title="Part of a parent/child post group">
          <Images className="size-3" aria-hidden="true" />
        </span>
      ) : null}
    </span>
  );
}

/** Names an element by its test id or first class, never by file names. */
const describeTarget = (element: Element | null): string => {
  if (!element) return 'nothing';
  const named = element.closest('[data-test-id]');
  const testId = named?.getAttribute('data-test-id');
  return testId ? `${element.tagName.toLowerCase()} in ${testId}` : `${element.tagName.toLowerCase()}.${element.classList[0] ?? ''}`;
};

/** Temporary: why a tap on the play button of a Library video opens the file on the iPhone. */
const logVideoTap = (phase: string, event: React.PointerEvent | React.MouseEvent) => {
  const under = document.elementFromPoint(event.clientX, event.clientY);
  logDeveloper(
    `Video tile ${phase} (${event.type}, ${'pointerType' in event ? event.pointerType : 'mouse'}) at ${Math.round(event.clientX)},${Math.round(event.clientY)}: ` +
    `target ${describeTarget(event.target as Element)}, element there ${describeTarget(under)}.`
  );
};

/** One Gallery tile: its picture, chips and sources, and a video that plays in place. */
export const GalleryCard = memo(function GalleryCard({
  stack,
  selected,
  sourceSites,
  starsEnabled,
  onFileOpen,
  onGiveStar
}: {
  stack: GalleryStack;
  selected: boolean;
  sourceSites: BooruSite[];
  starsEnabled: boolean;
  onFileOpen: (file: FileItem) => void;
  onGiveStar: (fileId: string) => Promise<void>;
}) {
  const file = stack.anchor;
  const [playing, setPlaying] = useState(false);
  const [starBusy, setStarBusy] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);
  // A tile stays mounted for the overscan rows past the viewport, so leaving
  // the screen has to pause the clip; unmounting alone comes too late.
  useEffect(() => {
    const card = cardRef.current;
    if (!playing || !card) return;
    const observer = new IntersectionObserver(([entry]) => {
      // The open menu pushes tiles off screen; the reader has not left them.
      if (!entry.isIntersecting && !useAppMenuStore.getState().open) videoRef.current?.pause();
    });
    observer.observe(card);
    return () => observer.disconnect();
  }, [playing]);
  const sourceIcons = gallerySourceIcons(stack.members, sourceSites);

  // A playing video takes the star count into its own row.
  const giveStar = async () => {
    setStarBusy(true);
    try {
      await onGiveStar(file.id);
    } finally {
      setStarBusy(false);
    }
  };
  const starChip = starsEnabled ? <StarChip file={file} busy={starBusy} onGive={() => void giveStar()} /> : null;

  return (
    <div
      ref={cardRef}
      className={`gallery-thumb is-sized${selected ? ' is-selected' : ''}`}
      data-file-id={file.id}
      data-select-key={file.id}
      style={{ '--gallery-thumb-ratio': cardRatio(file) } as React.CSSProperties}
      onPointerDownCapture={file.mediaType === 'VIDEO' ? (event) => logVideoTap('press', event) : undefined}
      onClickCapture={file.mediaType === 'VIDEO' ? (event) => logVideoTap('click', event) : undefined}
    >
      {selected ? (
        <span className="selection-check" aria-hidden="true">
          <Check />
        </span>
      ) : null}
      <button
        type="button"
        className="block border-0 bg-transparent p-0 text-left w-full h-full"
        data-test-id="file-card"
        aria-label={cardLabel(file, starsEnabled)}
        onClick={() => {
          if (file.mediaType === 'VIDEO') logDeveloper('Video tile opened its file from the tile button.');
          onFileOpen(file);
        }}
      >
        <CardPicture file={file} playing={playing} />
        {file.durationMs && !playing ? (
          <span className="gallery-chip gallery-chip-bottom left-2">{formatDuration(file.durationMs)}</span>
        ) : null}
        <CardBadges file={file} />
      </button>
      {playing ? (
        <CardVideo
          ref={videoRef}
          src={`${API_BASE}/files/${file.id}/content`}
          testId="gallery-inline-video"
          onOpen={() => onFileOpen(file)}
          trailing={starChip}
        />
      ) : null}
      {file.mediaType === 'VIDEO' && file.thumbUrl && !playing ? (
        <button
          type="button"
          className="explore-video-play gallery-video-play"
          data-test-id="gallery-video-play"
          aria-label={`Play video ${file.path}`}
          onClick={() => {
            logDeveloper('Video tile play button started the player.');
            setPlaying(true);
          }}
        >
          <Play aria-hidden="true" fill="currentColor" className="size-10 p-2" />
        </button>
      ) : null}
      {playing ? null : starChip}
      <div className="gallery-source-icons" role="group" aria-label={`Sources: ${sourceIcons.map((icon) => icon.label).join(', ')}`}>
        <GallerySourceIconList icons={sourceIcons} />
      </div>
    </div>
  );
});
