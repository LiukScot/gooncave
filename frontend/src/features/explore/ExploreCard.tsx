import { Check, Images, Play, WifiOff } from 'lucide-react';
import { memo, useState } from 'react';

import { ExploreCardActions } from './ExploreCardActions';
import { cardLabel, gridMedia, gridMotion } from './exploreCardMedia';
import { isVideoUrl, mediaSrc } from './exploreMedia';
import { explorePostKey } from './navSequence';
import { RemoteImage } from './RemoteImage';
import { useCardVisibility, useFullPreview } from './useCardVisibility';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';
import { ThumbnailMotion } from '@/components/ThumbnailMotion';
import { CardVideo } from '@/features/library/CardVideo';
import { GallerySourceIcon, GallerySourceIconList } from '@/features/library/GallerySourceIcon';
import type { GallerySourceIcon as GallerySourceIconValue } from '@/features/library/gallerySourceIcons';
import { TALLEST_TILE_RATIO, THUMB_SIZE, tileRatio } from '@/features/library/masonry';
import { ANIMATED_PICTURE } from '@/lib/freezePictures';
import { explainOfflineFile, useOnline } from '@/lib/online';

type ExploreCardProps = {
  /** Marks the tile for selection mode (`useGridSelection`). */
  selectKey?: string;
  selected?: boolean;
  posts: ExplorePost[];
  /** Part of a parent/child group; the detail view lists the rest of it. */
  hasRelations: (post: ExplorePost) => boolean;
  supportsVote: (post: ExplorePost) => boolean;
  canFavorite: (post: ExplorePost) => boolean;
  favorited: (post: ExplorePost) => boolean;
  voted: (post: ExplorePost) => 1 | -1 | null;
  voteBusy: (post: ExplorePost) => boolean;
  favoriteBusy: (post: ExplorePost) => boolean;
  sourceIcon: (post: ExplorePost) => GallerySourceIconValue;
  subscriptionReasons: (post: ExplorePost) => string[] | null;
  onOpen: (post: ExplorePost) => void;
  onVote: (post: ExplorePost, score: 1 | -1) => void;
  onFavorite: (post: ExplorePost) => void;
};





/**
 * Whether a card would draw the same: its posts and what each shows. The feed keeps every loaded
 * card mounted, so redrawing them all on an unrelated change (closing a post) froze the back
 * gesture for most of a second after a long scroll.
 */
const sameCard = (a: ExploreCardProps, b: ExploreCardProps): boolean =>
  a.selectKey === b.selectKey &&
  a.selected === b.selected &&
  a.onOpen === b.onOpen &&
  a.onVote === b.onVote &&
  a.onFavorite === b.onFavorite &&
  a.posts.length === b.posts.length &&
  a.posts.every((post, index) => {
    const [left, right] = [a.sourceIcon(post), b.sourceIcon(post)];
    return post === b.posts[index] &&
      a.hasRelations(post) === b.hasRelations(post) &&
      a.supportsVote(post) === b.supportsVote(post) &&
      a.canFavorite(post) === b.canFavorite(post) &&
      a.favorited(post) === b.favorited(post) &&
      a.voted(post) === b.voted(post) &&
      a.voteBusy(post) === b.voteBusy(post) &&
      a.favoriteBusy(post) === b.favoriteBusy(post) &&
      left.key === right.key && left.label === right.label && left.iconUrl === right.iconUrl &&
      a.subscriptionReasons(post)?.join('\n') === b.subscriptionReasons(post)?.join('\n');
  });

export const ExploreCard = memo(function ExploreCard({
  selectKey,
  selected = false,
  posts,
  hasRelations,
  supportsVote,
  canFavorite,
  favorited,
  voted,
  voteBusy,
  favoriteBusy,
  sourceIcon,
  subscriptionReasons,
  onOpen,
  onVote,
  onFavorite
}: ExploreCardProps) {
  const [activeIndex, setActiveIndex] = useState(0);
  const post = posts[activeIndex % posts.length];
  const online = useOnline();
  const isLibraryFile = post.siteId === LIBRARY_SITE_ID;
  // A site's post may open from the cache; a library file needs its original on this device.
  const unavailable = !online && isLibraryFile && post.libraryLocation !== 'LOCAL';
  const postKey = explorePostKey(post);
  const stacked = posts.length > 1;
  const activeSourceIcon = sourceIcon(post);
  const sourceIcons = Array.from(
    new Map(posts.map((candidate) => {
      const icon = sourceIcon(candidate);
      return [icon.key, icon];
    })).values()
  );
  const sourceNames = sourceIcons.map((icon) => icon.label).join(', ');
  const { resolvedUrl, requestFullPreview } = useFullPreview(post, postKey);
  // Booru thumbnails are stills even for video, so without this badge a
  // clip is indistinguishable from a picture until it is opened.
  const isVideo = isVideoUrl(post.fileUrl);
  const {
    cardFaceRef,
    inlineVideoRef,
    isPlayingVideo,
    playVideo,
    animatedGifVisible,
    heldHeight,
    setHeldHeight
  } = useCardVisibility({ postKey, isVideo, animatedGif: gridMotion(post, online, resolvedUrl).animatedGif });
  const awayHeight = heldHeight?.away ? heldHeight.height : null;
  const related = hasRelations(post);
  const reasons = subscriptionReasons(post);
  const firstPost = posts[0];
  const rawRatio =
    firstPost.previewUrl && firstPost.width && firstPost.height
      ? firstPost.width / firstPost.height
      : null;
  const thumbRatio = tileRatio(rawRatio);
  // A tile without a known ratio is square until its picture loads. Returning
  // above the reader, that change would push the posts they are looking at,
  // and WebKit does not keep the scroll position steady for them.
  const returningHeight = heldHeight && !heldHeight.away && !thumbRatio ? heldHeight.height : undefined;
  const { remoteMotion, animatedGif, gridUrl } = gridMedia(post, {
    online,
    resolvedUrl,
    animatedGifVisible,
    tall: rawRatio !== null && rawRatio < TALLEST_TILE_RATIO
  });
  // The score and heart; a playing video takes them into its own row.
  const actions = isLibraryFile || !online ? null : (
    <ExploreCardActions
      post={post}
      canVote={supportsVote(post)}
      favoriteAllowed={canFavorite(post)}
      isFavorited={favorited(post)}
      currentVote={voted(post)}
      voteBusy={voteBusy(post)}
      favoriteBusy={favoriteBusy(post)}
      onVote={onVote}
      onFavorite={onFavorite}
    />
  );
  const emptyTile = (text: string) => (
    <div
      className="rounded flex items-center justify-center bg-background h-full"
      // A tile with a known ratio already has its height; more would push the text past it.
      style={thumbRatio ? undefined : { minHeight: THUMB_SIZE }}
    >
      <span className="text-muted-foreground text-sm">{text}</span>
    </div>
  );
  const noPreview = emptyTile('no preview');

  return (
    <div
      className={`gallery-thumb explore-thumb${thumbRatio ? ' is-sized' : ''}${unavailable ? ' is-offline' : ''}${selected ? ' is-selected' : ''}`}
      data-select-key={selectKey}
      style={
        {
          '--gallery-thumb-max': `${THUMB_SIZE}px`,
          ...(thumbRatio ? { '--gallery-thumb-ratio': thumbRatio } : {})
        } as React.CSSProperties
      }
    >
      {selected ? (
        <span className="selection-check" aria-hidden="true">
          <Check />
        </span>
      ) : null}
      <div ref={cardFaceRef} className="explore-card-face">
      <button
        type="button"
        className="block border-0 bg-transparent p-0 text-left w-full h-full"
        style={returningHeight === undefined ? undefined : { height: returningHeight }}
        data-test-id="explore-card"
        data-detail-anchor={explorePostKey(post)}
        data-read-key={explorePostKey(post)}
        aria-label={cardLabel(post, { isVideo, reasons, related, unavailable })}
        aria-disabled={unavailable || undefined}
        onClick={() => (unavailable ? explainOfflineFile() : onOpen(post))}
      >
        {awayHeight !== null ? (
          <div data-test-id="explore-card-placeholder" style={{ height: awayHeight }} />
        ) : gridUrl && !isPlayingVideo ? (
          <RemoteImage
            src={gridUrl}
            alt={`Post ${post.remoteId} on ${post.siteName}`}
            width={post.width ?? THUMB_SIZE}
            height={post.height ?? THUMB_SIZE}
            className="gallery-thumb-img rounded"
            {...(animatedGif && gridUrl === post.fileUrl ? { [ANIMATED_PICTURE]: '' } : {})}
            // A card coming back within a screen loads at once; lazy loading waited for the
            // viewport on WebKit and a fast scroll showed the pictures filling in.
            loading={heldHeight ? 'eager' : 'lazy'}
            decoding="async"
            fetchPriority="low"
            // Cloudflare in front of danbooru's CDN answers 403 to a request
            // that carries no Referer at all, so its thumbnails never loaded.
            // `origin` sends the instance host and never the path, which is
            // where the search terms would sit.
            referrerPolicy="origin"
            fallback={noPreview}
            removed={isLibraryFile ? undefined : { post, fallback: emptyTile(`Removed from ${post.siteName}`) }}
            onLoad={(event) => {
              event.currentTarget.classList.add('is-loaded');
              setHeldHeight(null);
              if (post.engine !== 'furaffinity' || resolvedUrl) return;
              const image = event.currentTarget;
              const scale = window.devicePixelRatio || 1;
              const bounds = image.getBoundingClientRect();
              if (
                image.naturalWidth < bounds.width * scale ||
                image.naturalHeight < bounds.height * scale
              ) {
                requestFullPreview();
              }
            }}
          />
        ) : (
          noPreview
        )}
        {awayHeight === null && !isPlayingVideo ? <ThumbnailMotion poster={gridUrl} remote={remoteMotion} /> : null}
        {unavailable ? (
          <span className="gallery-offline-mark" data-test-id="card-offline" title="Not on this device: it opens when you reconnect">
            <WifiOff aria-hidden="true" />
          </span>
        ) : null}
      </button>
      {isPlayingVideo && post.fileUrl ? (
        <>
          <CardVideo
            ref={inlineVideoRef}
            src={mediaSrc(post.fileUrl)}
            testId="explore-inline-video"
            onOpen={() => onOpen(post)}
            trailing={actions}
          />
        </>
      ) : null}
      {isVideo && gridUrl && !isPlayingVideo && online ? (
        <button
          type="button"
          className="explore-video-play"
          data-test-id="explore-video-play"
          aria-label={`Play video ${post.remoteId} from ${post.siteName}`}
          onClick={playVideo}
        >
          <Play aria-hidden="true" fill="currentColor" className="size-10 p-2" />
        </button>
      ) : null}
      {reasons?.length ? (
        <span className="explore-card-chips right-2">
          <span
            className="gallery-chip max-w-40 truncate"
            data-test-id="explore-subscription-reasons"
            title={`Subscribed for ${reasons.join(', ')}`}
          >
            {reasons.join(', ')}
          </span>
        </span>
      ) : null}
      {related ? (
        <span className="explore-card-bottom-left">
          <span
            className="gallery-chip"
            data-test-id="explore-relations"
            title="Part of a parent/child post group"
          >
            <Images className="size-3" aria-hidden="true" />
          </span>
        </span>
      ) : null}
      {/* The merged grid interleaves sites, so every card keeps its source
          visible. A duplicate stack exposes every available source. */}
      {stacked ? (
        <button
          type="button"
          className="gallery-source-icons explore-source-icons is-stacked"
          aria-label={`Current source ${post.siteName}. Switch to the next duplicate. Sources: ${sourceNames}. ${activeIndex + 1} of ${posts.length}.`}
          title={`Switch source (${activeIndex + 1} of ${posts.length})`}
          onClick={() => setActiveIndex((index) => (index + 1) % posts.length)}
        >
          <GallerySourceIconList
            icons={sourceIcons}
            activeKey={activeSourceIcon.key}
          />
        </button>
      ) : (
        <div
          className="gallery-source-icons explore-source-icons"
          role="group"
          aria-label={`Source: ${sourceNames}`}
        >
          <GallerySourceIcon icon={activeSourceIcon} />
        </div>
      )}
      {isPlayingVideo ? null : actions}
      </div>
    </div>
  );
}, sameCard);
