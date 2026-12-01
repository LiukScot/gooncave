import { Check, ChevronUp, Heart, Images, Play, WifiOff } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

import { gridImageUrlFor, isGifPost, isGifUrl, isVideoUrl, mediaSrc } from './exploreMedia';
import { loadFurAffinityGridPreview } from './explorePostDetails';
import { explorePostKey } from './navSequence';
import { RemoteImage } from './RemoteImage';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';
import { ThumbnailMotion } from '@/components/ThumbnailMotion';
import { CardVideo } from '@/features/library/CardVideo';
import { GallerySourceIcon, GallerySourceIconList } from '@/features/library/GallerySourceIcon';
import type { GallerySourceIcon as GallerySourceIconValue } from '@/features/library/gallerySourceIcons';
import { TALLEST_TILE_RATIO, THUMB_SIZE, tileRatio } from '@/features/library/masonry';
import { ANIMATED_PICTURE } from '@/lib/freezePictures';
import { explainOfflineFile, useOnline } from '@/lib/online';
import { useAppMenuStore } from '@/stores/appMenuStore';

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

/** FurAffinity's full file, read once the card finds its thumbnail too small for the tile. */
function useFullPreview(post: ExplorePost, postKey: string) {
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

/** The picture a card shows, and the clip that plays over it. */
function gridMedia(
  post: ExplorePost,
  { online, resolvedUrl, animatedGifVisible, tall }: {
    online: boolean;
    resolvedUrl: string | null;
    animatedGifVisible: boolean;
    tall: boolean;
  }
) {
  const remoteMotion = online ? post.motionThumbnailUrl ??
    (resolvedUrl?.startsWith('/explore/media/') && isGifUrl(resolvedUrl) ? `${resolvedUrl}&motion=1` : null) : null;
  const animatedGif = !remoteMotion && isGifPost(post);
  const gridPost = animatedGif && !animatedGifVisible
    ? { ...post, fileUrl: null }
    : post;
  const gridUrl = !online && post.libraryThumbUrl
    ? post.libraryThumbUrl
    : post.siteId === LIBRARY_SITE_ID && post.previewUrl
      ? post.previewUrl
      : remoteMotion
        ? [post.sampleUrl, post.previewUrl].find((url) => url && url !== post.fileUrl && !isGifUrl(url) && !isVideoUrl(url)) ?? null
        : resolvedUrl
          ? resolvedUrl
        : gridImageUrlFor(gridPost, tall);
  return { remoteMotion, animatedGif, gridUrl };
}

/** What a screen reader says for the card's open button. */
function cardLabel(
  post: ExplorePost,
  { isVideo, reasons, related, unavailable }: {
    isVideo: boolean;
    reasons: string[] | null;
    related: boolean;
    unavailable: boolean;
  }
) {
  const subscriptionLabel = reasons?.length
    ? `, subscribed for ${reasons.join(', ')}`
    : '';
  const scoreLabel =
    reasons === null && post.score !== null
      ? `, score ${post.score}`
      : '';
  return `${post.siteId === LIBRARY_SITE_ID ? 'Open file' : `Open post ${post.remoteId}`} from ${post.siteName}${
    isVideo ? ' (video)' : ''
  }${subscriptionLabel}${scoreLabel}${
    related ? ', has related posts' : ''
  }${unavailable ? ', cannot open while offline' : ''}`;
}

function ExploreCardActions({
  post,
  canVote,
  favoriteAllowed,
  isFavorited,
  currentVote,
  voteBusy,
  favoriteBusy,
  onVote,
  onFavorite
}: {
  post: ExplorePost;
  canVote: boolean;
  favoriteAllowed: boolean;
  isFavorited: boolean;
  currentVote: 1 | -1 | null;
  voteBusy: boolean;
  favoriteBusy: boolean;
  onVote: ExploreCardProps['onVote'];
  onFavorite: ExploreCardProps['onFavorite'];
}) {
  return (
    <span className="explore-card-actions">
      {canVote ? (
        <button
          type="button"
          className={`gallery-chip gallery-vote-button${currentVote === 1 ? ' is-voted' : ''}`}
          data-test-id="explore-upvote"
          aria-label={`${currentVote === 1 ? 'Undo upvote' : 'Upvote'}; score ${post.score ?? 'unavailable'}`}
          aria-pressed={currentVote === 1}
          disabled={voteBusy}
          onClick={() => onVote(post, 1)}
        >
          <ChevronUp className="size-3 gallery-vote-arrow" aria-hidden="true" />
          <span>{post.score ?? '—'}</span>
        </button>
      ) : post.score !== null ? (
        <span className="gallery-chip" data-test-id="explore-score">
          <span className="sr-only">Score </span>
          {post.score}
        </span>
      ) : null}
      <button
        type="button"
        className={`explore-action-btn${isFavorited ? ' is-active' : ''}`}
        aria-label={isFavorited ? 'Unfavorite' : 'Favorite'}
        aria-pressed={isFavorited}
        aria-busy={favoriteBusy}
        disabled={!favoriteAllowed}
        title={
          favoriteAllowed
            ? isFavorited
              ? 'Remove from favorites and delete the saved copy'
              : 'Favorite and save to your library now'
            : `Favorites are unavailable for ${post.siteName}. Check supported features and credentials in Settings → Accounts.`
        }
        onClick={() => onFavorite(post)}
      >
        <Heart
          className="size-4"
          aria-hidden="true"
          fill={isFavorited ? 'currentColor' : 'none'}
        />
      </button>
    </span>
  );
}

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
  const [playingVideoKey, setPlayingVideoKey] = useState<string | null>(null);
  const [animatedGifVisible, setAnimatedGifVisible] = useState(true);
  // The height a card far from the viewport keeps once it has released its media,
  // and keeps on its way back until the picture has loaded again.
  const [heldHeight, setHeldHeight] = useState<{ height: number; away: boolean } | null>(null);
  const awayHeight = heldHeight?.away ? heldHeight.height : null;
  const cardFaceRef = useRef<HTMLDivElement>(null);
  const inlineVideoRef = useRef<HTMLVideoElement>(null);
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
  // Booru thumbnails are stills even for video, so without this badge a
  // clip is indistinguishable from a picture until it is opened.
  const isVideo = isVideoUrl(post.fileUrl);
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
          onClick={() => setPlayingVideoKey(postKey)}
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
