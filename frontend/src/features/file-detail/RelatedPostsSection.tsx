import React from 'react';

import type { RelatedPost } from '@/api';
import { RemoteImage } from '@/features/explore/RemoteImage';

/**
 * The parent/child group of the open post, as a strip of thumbnails: the
 * parent first, then its children, with the post already on screen marked.
 *
 * Nothing is rendered when the post stands alone, so the section never shows
 * an empty box on the many files that have no relatives.
 */
function RelationThumb({ post }: { post: RelatedPost }): React.ReactElement {
  const url = post.previewUrl ?? post.sampleUrl;
  const blank = <span className="file-detail-relation-blank">no preview</span>;
  if (!url) return blank;
  return (
    <RemoteImage
      src={url}
      alt={`Post ${post.remoteId}`}
      loading="lazy"
      decoding="async"
      // danbooru's CDN answers 403 without a Referer; `origin` sends the host
      // and never the path.
      referrerPolicy="origin"
      fallback={blank}
    />
  );
}

export function RelatedPostsSection({
  posts,
  loading,
  expected,
  savedOpenInLibrary,
  onOpen
}: {
  posts: readonly RelatedPost[];
  /** The booru is still answering. */
  loading: boolean;
  /**
   * Whether relatives are known to exist before the answer arrives — the
   * grid already knows, so the strip can hold its place instead of appearing
   * under the reader's eyes and pushing the tags down.
   */
  expected: boolean;
  /** Whether `onOpen` opens a post already saved as its Library file rather than in explore. */
  savedOpenInLibrary: boolean;
  /** Opens one inside GoonCave: the library file, or the post in explore. */
  onOpen: (post: RelatedPost) => void;
}): React.ReactElement | null {
  const pending = loading && expected && posts.length === 0;
  if (!posts.length && !pending) return null;
  return (
    <>
      <div className="file-detail-section-divider" />
      <div className="file-detail-section mb-4">
        <div className="file-detail-section-head">
          <div className="uppercase font-semibold file-detail-section-title">
            Related posts
          </div>
        </div>
        <div className="file-detail-relations" data-test-id="related-posts">
          {pending
            ? [0, 1].map((slot) => (
                <span
                  key={slot}
                  className="file-detail-relation is-pending"
                  aria-hidden="true"
                />
              ))
            : posts.map((post) => (
                <button
                  type="button"
                  key={post.remoteId}
                  className={`file-detail-relation${post.isCurrent ? ' is-current' : ''}`}
                  onClick={() => onOpen(post)}
                  disabled={post.isCurrent}
                  // Colour alone would not say which one is open, and the
                  // label below is the only one a screen reader gets.
                  aria-current={post.isCurrent ? 'true' : undefined}
                  title={
                    post.isCurrent
                      ? `Post ${post.remoteId} — the one you are looking at`
                      : savedOpenInLibrary && post.libraryFileId
                        ? `Open post ${post.remoteId} in your library`
                        : `Open post ${post.remoteId} in explore`
                  }
                >
                  <RelationThumb post={post} />
                  <span className="file-detail-relation-label">
                    {post.isParent ? 'parent' : `#${post.remoteId}`}
                  </span>
                </button>
              ))}
        </div>
      </div>
    </>
  );
}
