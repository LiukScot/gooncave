import { Loader2 } from 'lucide-react';
import React from 'react';

import { layerClass, type LayerMedia, mediaWrapClass, mediaWrapStyle } from './layerMedia';
import { PhoneActions } from './PhoneActions';
import { RelatedPostsSection } from './RelatedPostsSection';
import { SourceTextSection } from './SourceTextSection';
import type { useDetailMedia } from './useDetailMedia';
import type { DetailSwipe } from './useDetailSwipe';

import type { PoolNavigator, RelatedPost } from '@/api';
import { PoolNavigators } from '@/features/pools/PoolNavigators';
import { useShowsSection } from '@/stores/appearanceStore';

type Direction = 'prev' | 'next' | null;

/** What the frame needs of the swipe (`useDetailSwipe`). */
export type DetailFrameSwipe = Pick<DetailSwipe, 'frameRef' | 'offset' | 'transitioning' | 'onTouchStart' | 'onTouchEnd'>;

/**
 * The frame around the detail track, for a Gallery file or an Explore post: the overlay's pointer
 * watch, the swipe's touches and the three panels sliding together. `children` sit outside the
 * track, so they stay still while it slides.
 */
export function DetailFrame({
  overlay,
  swipe,
  fullscreen,
  video,
  layers,
  children
}: {
  overlay: ReturnType<typeof useDetailMedia>['overlay'];
  swipe: DetailFrameSwipe;
  fullscreen: boolean;
  video: boolean;
  /** The previous, open and next panels, in that order. */
  layers: readonly [React.ReactNode, React.ReactNode, React.ReactNode];
  children?: React.ReactNode;
}): React.ReactElement {
  const flags = [
    overlay.active && 'is-overlay-active',
    overlay.dismissed && 'is-overlay-dismissed',
    fullscreen && 'is-fullscreen',
    video && 'is-video',
    (swipe.offset !== 0 || swipe.transitioning) && 'is-swiping'
  ].filter(Boolean);
  return (
    <div
      ref={swipe.frameRef}
      className={['file-detail-frame', ...flags].join(' ')}
      onPointerMoveCapture={overlay.onPointerActivity}
      onPointerLeave={overlay.onPointerActivity}
      onPlayCapture={overlay.show}
      onPointerDownCapture={overlay.onPointerDownCapture}
      onPointerUpCapture={overlay.onPointerUpCapture}
      onClickCapture={overlay.onClickCapture}
      onPointerCancelCapture={overlay.onPointerCancelCapture}
      onTouchStart={swipe.onTouchStart}
      onTouchEnd={swipe.onTouchEnd}
      onTouchCancel={swipe.onTouchEnd}
    >
      <div
        className={`file-detail-track${swipe.transitioning ? ' is-transitioning' : ''}`}
        style={{
          transform: `translate3d(calc(-100% - var(--file-detail-swipe-gap) + ${swipe.offset}px), 0, 0)`
        }}
      >
        {layers[0]}
        {layers[1]}
        {layers[2]}
      </div>
      {children}
    </div>
  );
}

/** The slot of a neighbour that does not exist, so the track keeps its three places. */
export function EmptyLayer({ direction }: { direction: Direction }): React.ReactElement {
  return (
    <div
      className={`file-detail-panel file-detail-panel-preview file-detail-panel-${direction}`}
      aria-hidden="true"
    />
  );
}

/**
 * The next slot while the next page of results is on its way: a swipe past the last loaded post
 * waits here, so the reader sees why the picture has not changed.
 */
export function LoadingLayer({ direction }: { direction: Direction }): React.ReactElement {
  return (
    <div className={`file-detail-panel file-detail-panel-preview file-detail-panel-${direction} file-detail-loading-layer`}>
      <p role="status" className="file-detail-loading-text">
        <Loader2 className="size-5 animate-spin" aria-hidden="true" />
        Loading more posts…
      </p>
    </div>
  );
}

/**
 * One of the three panels of the detail track, for a Gallery file or an Explore post. The open
 * item (`direction` null) and its two neighbours share this frame, so a control added here is on
 * all three: the neighbour that slides in during a swipe cannot lack a button the item it becomes
 * will have. A neighbour is `inert`, takes no gestures and shows no actions or arrows.
 */
export function DetailLayer({
  media,
  direction,
  fullscreen,
  gestures,
  arrows,
  picture,
  back,
  actions,
  actionsInFullscreen,
  fullscreenToggle,
  children
}: {
  media: LayerMedia;
  direction: Direction;
  fullscreen: boolean;
  gestures: Pick<ReturnType<typeof useDetailMedia>, 'zoom' | 'mediaShape' | 'doubleTap'>;
  /** The previous and next arrows, shown on the open item outside fullscreen. */
  arrows: React.ReactNode;
  picture: React.ReactNode;
  back: React.ReactNode;
  /** The open item's floating actions. */
  actions: React.ReactNode;
  /** Whether the actions stay on screen in fullscreen (an Appearance setting). */
  actionsInFullscreen: boolean;
  fullscreenToggle: React.ReactNode;
  /** The sections under the media. */
  children: React.ReactNode;
}): React.ReactElement {
  const active = direction === null;
  const { zoom, mediaShape, doubleTap } = gestures;
  const handlers = active ? { ...zoom.handlers, ...doubleTap, ...mediaShape.handlers } : {};
  return (
    <div
      className={layerClass(media, direction)}
      aria-hidden={active ? undefined : true}
      inert={active ? undefined : true}
    >
      <div
        ref={active ? zoom.wrapRef : undefined}
        className={mediaWrapClass(media, {
          active,
          fullscreen,
          zoomed: zoom.zoomed,
          shapeLoaded: Boolean(mediaShape.aspect)
        })}
        {...handlers}
        style={mediaWrapStyle(media, active ? { zoom: zoom.transform, aspect: mediaShape.aspect } : null)}
      >
        {active && !fullscreen ? arrows : null}
        {picture}
        {fullscreen ? null : back}
        {active && (!fullscreen || actionsInFullscreen) ? <PhoneActions>{actions}</PhoneActions> : null}
        {fullscreen ? null : fullscreenToggle}
      </div>
      <div className={`container file-detail-body${active ? '' : ' file-detail-preview-body'}`}>
        {children}
      </div>
    </div>
  );
}

/** The open item's pools, relatives and uploader's text, each when Appearance shows it. */
export function OpenItemSections({
  pools,
  related,
  relatedExpected,
  savedOpenInLibrary,
  onOpenRelated,
  texts
}: {
  pools: readonly PoolNavigator[];
  related: { posts: readonly RelatedPost[]; loading: boolean };
  relatedExpected: boolean;
  savedOpenInLibrary: boolean;
  onOpenRelated: (post: RelatedPost) => void;
  texts: React.ComponentProps<typeof SourceTextSection>;
}): React.ReactElement {
  const shows = useShowsSection();
  return (
    <>
      {shows('pools') ? <PoolNavigators pools={pools} /> : null}
      {shows('related') ? (
        <RelatedPostsSection
          posts={related.posts}
          loading={related.loading}
          expected={relatedExpected}
          savedOpenInLibrary={savedOpenInLibrary}
          onOpen={onOpenRelated}
        />
      ) : null}
      {shows('description') ? <SourceTextSection {...texts} /> : null}
    </>
  );
}

/** The "File info" section of a detail panel; a neighbour passes no rows and keeps only the title. */
export function FileInfoSection({ children }: { children: React.ReactNode }): React.ReactElement {
  return (
    <>
      <div className="file-detail-section-divider" />
      <div className="file-detail-section mb-4">
        <div className="file-detail-section-head">
          <div className="uppercase font-semibold file-detail-section-title">File info</div>
        </div>
        {children}
      </div>
    </>
  );
}
