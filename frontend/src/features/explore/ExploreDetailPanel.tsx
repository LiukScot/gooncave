import { useQueryClient } from '@tanstack/react-query';
import { ChevronLeft, Heart } from 'lucide-react';
import React, { useEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';

import { ExploreComments } from './ExploreComments';
import { FullMediaStatus, groupPostTags, PostInfoSection, PostMedia, PostTagsSection, useCopiedPostLink, usePostDetails } from './ExploreDetailParts';
import { displayUrlFor, isVideoUrl } from './exploreMedia';
import { preloadAdjacentFurAffinityImages } from './explorePostDetails';
import { layerTags, NeighbourThumb, postLayerMedia } from './postLayer';
import { PostMoreMenu } from './PostMoreMenu';
import { prefetchNeighbors } from './prefetchNeighbors';

import type { ExplorePost } from '@/api';
import { DetailLayer, EmptyLayer, OpenItemSections } from '@/features/file-detail/DetailLayer';
import { FullscreenButton, OverlayButton, WindowBarBack } from '@/features/file-detail/DetailSections';
import { shareLink } from '@/features/file-detail/share';
import { useExplorePostText } from '@/features/file-detail/SourceTextSection';
import { NavArrows } from '@/features/file-detail/StarControls';
import { useDetailKeyboard } from '@/features/file-detail/useDetailKeyboard';
import { useDetailMedia } from '@/features/file-detail/useDetailMedia';
import { useBodyScrollLock, useDetailSwipe } from '@/features/file-detail/useDetailSwipe';
import { useRelatedPosts } from '@/features/file-detail/useRelatedPosts';
import { usePoolNavigators } from '@/features/pools/usePoolNavigators';
import { withShortcutHint } from '@/features/shortcuts/shortcuts';
import { useShortcuts } from '@/features/shortcuts/useShortcuts';
import { useDeviceProfile } from '@/hooks/device';
import { useExtraSettings } from '@/hooks/settings';
import { useOnline } from '@/lib/online';
import { useShowsSection } from '@/stores/appearanceStore';
import type { NeighbourPreview } from '@/stores/exploreUiStore';


/**
 * A remote post in the shape of the gallery's file detail: same frame, same
 * zoomable media, same fullscreen toggle, same neighbour arrows, same
 * sections in the same order, same keys.
 *
 * What differs is only what a remote post can offer. There is no file to
 * delete and no source to look up, so that section carries the post's origin
 * instead, and the vote goes to the booru rather than the local database.
 */
export function ExploreDetailPanel({
  post,
  prevPost,
  nextPost,
  prevPreview = null,
  nextPreview = null,
  supportsVote,
  canVote,
  canFavorite,
  favorited,
  voted,
  voteBusy,
  favoriteBusy,
  backLabel,
  hasPrev,
  hasNext,
  onGoRelative,
  onClose,
  onVote,
  onFavorite,
  onSelectTag,
  onOpenRelated
}: {
  post: ExplorePost;
  /** The neighbours, so a swipe slides in a picture rather than a blank. */
  prevPost: ExplorePost | null;
  /** Stands in for a neighbour that is a gallery file, not an explore post. */
  prevPreview?: NeighbourPreview | null;
  nextPreview?: NeighbourPreview | null;
  nextPost: ExplorePost | null;
  /** The booru has a vote API. */
  supportsVote: boolean;
  /** …and this account has the credentials to use it. */
  canVote: boolean;
  /** The booru takes favorites and this account can send one. */
  canFavorite: boolean;
  favorited: boolean;
  voted: 1 | -1 | null;
  voteBusy: boolean;
  /** Favoriting downloads the file, so it owns its own wait. */
  favoriteBusy: boolean;
  backLabel: string;
  hasPrev: boolean;
  hasNext: boolean;
  onGoRelative: (delta: number) => void;
  onClose: () => void;
  onVote: (score: 1 | -1) => void;
  onFavorite: () => void;
  onSelectTag: (tag: string, category: string) => void;
  /** Swaps the open post for one of its relatives, without leaving explore. */
  onOpenRelated: (post: ExplorePost) => void;
}): React.ReactElement {
  const shortcuts = useShortcuts();
  const queryClient = useQueryClient();
  const online = useOnline();
  const [mediaFullscreen, setMediaFullscreen] = useState(false);
  const currentVideoRef = useRef<HTMLVideoElement | null>(null);
  const postKey = `${post.siteId}:${post.remoteId}`;
  const { fullscreenActions, videoSkipSeconds } = useExtraSettings();
  const { zoom, mediaShape, doubleTap, overlay } = useDetailMedia({
    itemKey: postKey,
    fullscreen: mediaFullscreen,
    toggleFullscreen: () => setMediaFullscreen(!mediaFullscreen)
  });
  // Same gesture as the gallery: the neighbour arrives on a swipe, and the
  // page underneath stays put while one is in flight.
  const swipe = useDetailSwipe({
    open: true,
    itemKey: postKey,
    canPrev: hasPrev,
    canNext: hasNext,
    onCommit: onGoRelative
  });
  useBodyScrollLock(mediaFullscreen || swipe.locked);
  const {
    detailTags,
    resolvedFileUrl,
    needsFullMedia,
    fullMediaLoading,
    fullMediaError,
    retry: retryFullMedia
  } = usePostDetails(post, postKey);
  const mediaPost = resolvedFileUrl
    ? { ...post, sampleUrl: null, fileUrl: resolvedFileUrl }
    : post;
  const mediaUrl = displayUrlFor(mediaPost);
  const isVideo = isVideoUrl(mediaPost.fileUrl);

  // The same keys the gallery detail binds, read from the same user bindings: Esc leaves
  // fullscreen first and only then the post, so one press never does both.
  const keyHandlers = useMemo(() => ({
    prev: () => onGoRelative(-1),
    next: () => onGoRelative(1),
    close: () => (mediaFullscreen ? setMediaFullscreen(false) : onClose()),
    fullscreen: () => setMediaFullscreen(!mediaFullscreen),
    voteUp: canVote ? () => onVote(1) : undefined,
    voteDown: canVote ? () => onVote(-1) : undefined,
    favorite: canFavorite ? onFavorite : undefined
  }), [canFavorite, canVote, mediaFullscreen, onClose, onFavorite, onGoRelative, onVote]);
  useDetailKeyboard(true, currentVideoRef, keyHandlers);

  useEffect(() => {
    // Fire and forget: preloading must never delay rendering the open post.
    void preloadAdjacentFurAffinityImages(post, nextPost, prevPost);
    prefetchNeighbors(queryClient, [nextPost, prevPost]);
  }, [post, nextPost, prevPost, queryClient]);

  const tags = detailTags ?? post.tags;

  // The variants filed under the same parent. The search answer already says
  // whether there are any, so a lone post costs no request.
  const related = useRelatedPosts({ kind: 'post', post });
  // e621 puts the pool ids in the search result, so a post in none costs no
  // request at all.
  const pools = usePoolNavigators({ kind: 'post', post });
  const postTexts = useExplorePostText(post);
  const nativeShare = useDeviceProfile().data?.capabilities?.shareSheet === true;

  const tagGroups = useMemo(
    () => groupPostTags(tags, post.siteName),
    [tags, post.siteName]
  );

  // A disabled control with a cheerful "Vote up" tooltip reads as broken, so
  // the buttons carry the reason instead of the shortcut they cannot fire.
  const voteHint = (label: string, binding: string) =>
    canVote
      ? withShortcutHint(label, binding)
      : `Add an API key for ${post.siteName} under Settings → Favorites accounts to vote`;

  const postLink = useCopiedPostLink(post.sourceUrl);
  const sharePostLink = async (): Promise<void> => {
    try {
      const outcome = await shareLink(
        post.sourceUrl,
        `Post #${post.remoteId} on ${post.siteName}`,
        nativeShare
      );
      if (outcome === 'copied') postLink.noteCopied();
    } catch {
      toast.error('Could not copy the post link');
    }
  };

  // Never in fullscreen: there the picture is the whole screen, and the way
  // back out of that is the fullscreen toggle, not a second arrow.
  const backButton = (
    <OverlayButton
      icon={ChevronLeft}
      className="file-detail-overlay-back"
      label={backLabel}
      onClick={() => onClose()}
    />
  );

  // Shared by the inline row and the phone actions.
  const favoriteButton = (
    <OverlayButton
      icon={Heart}
      on={favorited}
      busy={favoriteBusy}
      label={favorited ? 'Unfavorite' : 'Favorite'}
      title={
        !canFavorite
          ? `Favorites are unavailable for ${post.siteName}. Check supported features and credentials in Settings → Accounts.`
          : favorited
            ? withShortcutHint(
                'Remove from favorites and delete the saved copy',
                shortcuts.favorite
              )
            : withShortcutHint(
                'Favorite and save to your library now',
                shortcuts.favorite
              )
      }
      disabled={!canFavorite}
      onClick={onFavorite}
    />
  );
  const shareTitle = `Share the link to this post on ${post.siteName}`;
  const voteUpTitle = voteHint(voted === 1 ? 'Voted up' : 'Vote up', shortcuts.voteUp);
  const voteDownTitle = voteHint(voted === -1 ? 'Voted down' : 'Vote down', shortcuts.voteDown);

  const fullscreenToggle = (
    <FullscreenButton
      fullscreen={mediaFullscreen}
      shortcut={shortcuts.fullscreen}
      onToggle={() => setMediaFullscreen(!mediaFullscreen)}
    />
  );

  // A neighbour is made of its thumbnail and, when it is a full post, its tags.
  const shows = useShowsSection();
  const renderLayer = (
    layer: ExplorePost | NeighbourPreview | null,
    direction: 'prev' | 'next' | null
  ) => {
    if (!layer) return <EmptyLayer direction={direction} />;
    const active = direction === null;
    const siteName = 'siteName' in layer ? layer.siteName : post.siteName;
    return (
      <DetailLayer
        media={postLayerMedia(layer, active ? isVideo : null)}
        direction={direction}
        fullscreen={mediaFullscreen}
        gestures={{ zoom, mediaShape, doubleTap }}
        arrows={
          <NavArrows
            peek={false}
            hasPrev={hasPrev}
            hasNext={hasNext}
            prevTitle={withShortcutHint('Previous post', shortcuts.prev)}
            nextTitle={withShortcutHint('Next post', shortcuts.next)}
            onGo={onGoRelative}
          />
        }
        picture={active ? (
          <PostMedia
            post={post}
            postKey={postKey}
            mediaUrl={mediaUrl}
            isVideo={isVideo}
            online={online}
            videoSkipSeconds={videoSkipSeconds}
            videoRef={currentVideoRef}
          />
        ) : <NeighbourThumb url={layer.previewUrl} />}
        back={backButton}
        actions={
          <PostMoreMenu
            menuOnly={mediaFullscreen}
            favorite={favoriteButton}
            shareTitle={shareTitle}
            onShare={() => void sharePostLink()}
            vote={supportsVote ? {
              voted,
              disabled: voteBusy || !canVote,
              upTitle: voteUpTitle,
              downTitle: voteDownTitle,
              onVote
            } : undefined}
          />
        }
        actionsInFullscreen={fullscreenActions}
        fullscreenToggle={fullscreenToggle}
      >
        {active && needsFullMedia && !resolvedFileUrl ? (
          <FullMediaStatus loading={fullMediaLoading} error={fullMediaError} onRetry={retryFullMedia} />
        ) : null}
        {active ? (
          <OpenItemSections
            pools={pools.pools}
            related={related}
            relatedExpected={Boolean(post.parentId) || post.hasChildren}
            onOpenRelated={onOpenRelated}
            texts={postTexts}
          />
        ) : null}
        {shows('tags') ? (
          <PostTagsSection groups={active ? tagGroups : layerTags(layer, siteName)} siteName={siteName} onSelectTag={onSelectTag} />
        ) : null}
        {active && shows('comments') ? <ExploreComments post={post} /> : null}
        {shows('info') ? (
          <PostInfoSection
            post={post}
            tagCount={tags.length}
            active={active}
            copied={postLink.copied}
            onCopy={() => void postLink.copy()}
          />
        ) : null}
      </DetailLayer>
    );
  };

  return (
    <div
      ref={swipe.frameRef}
      className={`file-detail-frame${overlay.active ? ' is-overlay-active' : ''}${overlay.dismissed ? ' is-overlay-dismissed' : ''}${mediaFullscreen ? ' is-fullscreen' : ''}${
        isVideo ? ' is-video' : ''
      }${swipe.offset !== 0 || swipe.transitioning ? ' is-swiping' : ''}`}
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
        {renderLayer(prevPost ?? prevPreview, 'prev')}
        {renderLayer(post, null)}
        {renderLayer(nextPost ?? nextPreview, 'next')}
      </div>
      {mediaFullscreen ? null : <WindowBarBack label={backLabel} onClick={() => onClose()} />}
      {/* Outside the media wrap: in fullscreen the picture covers the screen,
          and a control nested in it would be the thing the exit tap has to
          miss. */}
      {mediaFullscreen ? fullscreenToggle : null}
    </div>
  );
}
