import { gridImageUrlFor, isGifPost, isGifUrl, isVideoUrl } from './exploreMedia';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';

/**
 * The clip a card plays over its picture: the site's motion preview of a GIF, or the core's
 * from a resolved GIF file. `animatedGif` is a GIF with no such clip, shown as the GIF itself.
 */
export function gridMotion(post: ExplorePost, online: boolean, resolvedUrl: string | null) {
  const remoteMotion = online ? post.motionThumbnailUrl ??
    (resolvedUrl?.startsWith('/explore/media/') && isGifUrl(resolvedUrl) ? `${resolvedUrl}&motion=1` : null) : null;
  return { remoteMotion, animatedGif: !remoteMotion && isGifPost(post) };
}

/** The picture a card shows, and the clip that plays over it. */
export function gridMedia(
  post: ExplorePost,
  { online, resolvedUrl, animatedGifVisible, tall }: {
    online: boolean;
    resolvedUrl: string | null;
    animatedGifVisible: boolean;
    tall: boolean;
  }
) {
  const { remoteMotion, animatedGif } = gridMotion(post, online, resolvedUrl);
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
export function cardLabel(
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
