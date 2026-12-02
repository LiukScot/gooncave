import { Check, Copy } from 'lucide-react';
import React, { useEffect, useState } from 'react';
import { toast } from 'sonner';

import { mediaSrc } from './exploreMedia';
import { loadExplorePostDetails } from './explorePostDetails';
import { ExploreVideo } from './ExploreVideo';
import { needsDetailTags } from './prefetchNeighbors';
import { ratingLabel } from './rating';
import { RemoteImage } from './RemoteImage';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';
import { TagPills } from '@/features/file-detail/DetailSections';
import type { TagEntry, TagGroup } from '@/features/file-detail/fileDetailTypes';
import { rewindVideoBeforeEnd, restartVideoLoop } from '@/features/file-detail/videoLoop';
import { readVideoSound, writeVideoSound } from '@/features/file-detail/videoVolume';
import { formatDateTime } from '@/lib/format';

/**
 * Grouped by the category the booru filed each tag under, exactly as the
 * gallery groups a local file's tags — which also stops the section header
 * and a single "tags" subheading from saying the same word twice.
 */
export function groupPostTags(
  tags: ExplorePost['tags'],
  siteName: string
): TagGroup[] {
  const byCategory = new Map<string, TagEntry[]>();
  // A booru's tag string can name the same tag twice; two pills with the
  // same key is a React warning and a duplicate on screen.
  const seen = new Set<string>();
  for (const { tag, category } of tags) {
    if (seen.has(tag)) continue;
    seen.add(tag);
    const entries = byCategory.get(category) ?? [];
    entries.push({
      tag,
      originals: [tag],
      category,
      sources: new Set([siteName]),
      score: null
    });
    byCategory.set(category, entries);
  }
  return Array.from(byCategory, ([category, entries]) => ({
    category,
    tags: entries
  }));
}

const formatBytes = (bytes: number | null): string => {
  if (!bytes) return '';
  const mb = bytes / 1024 / 1024;
  return mb >= 1 ? `${mb.toFixed(1)} MB` : `${Math.round(bytes / 1024)} KB`;
};

/** What the search response leaves out: tags with categories, and FurAffinity's full file. */
export function usePostDetails(post: ExplorePost, postKey: string) {
  const [resolvedMedia, setResolvedMedia] = useState<{
    postKey: string;
    fileUrl: string;
  } | null>(null);
  const [detailAttempt, setDetailAttempt] = useState(0);
  const [fullMediaLoading, setFullMediaLoading] = useState(false);
  const [fullMediaError, setFullMediaError] = useState<{
    postKey: string;
    message: string;
  } | null>(null);
  const resolvedFileUrl =
    resolvedMedia?.postKey === postKey ? resolvedMedia.fileUrl : null;

  // A listing that reports no categories files everything under 'general'.
  // The categories exist, they are just not in the search response, so the
  // detail view asks for them once per post (issue #311). A History post is
  // saved without tags, so it asks too.
  const [detailTags, setDetailTags] = useState<{
    postKey: string;
    tags: ExplorePost['tags'];
  } | null>(null);
  const uncategorised = needsDetailTags(post);
  const needsFullMedia = post.engine === 'furaffinity' && !post.fileUrl;

  useEffect(() => {
    setDetailTags(null);
    setFullMediaError(null);
    if (!uncategorised && !needsFullMedia) return;
    setFullMediaLoading(needsFullMedia);
    let disposed = false;
    loadExplorePostDetails({ siteId: post.siteId, remoteId: post.remoteId })
      .then((result) => {
        if (disposed) return;
        if (result.tags.length) setDetailTags({ postKey, tags: result.tags });
        if (result.fileUrl) {
          setResolvedMedia({ postKey, fileUrl: result.fileUrl });
        } else if (needsFullMedia) {
          setFullMediaError({
            postKey,
            message: 'FurAffinity did not return a full-resolution file.'
          });
        }
      })
      .catch((err: Error) => {
        if (disposed) return;
        if (needsFullMedia) setFullMediaError({ postKey, message: err.message });
        else console.warn(`[explore] post tags failed: ${err.message}`);
      })
      .finally(() => {
        if (!disposed) setFullMediaLoading(false);
      });
    return () => {
      disposed = true;
    };
  }, [
    post.siteId,
    post.remoteId,
    postKey,
    uncategorised,
    needsFullMedia,
    detailAttempt
  ]);

  return {
    // The panel stays mounted from post to post: what is kept for another post is not this one's.
    detailTags: detailTags?.postKey === postKey ? detailTags.tags : null,
    resolvedFileUrl,
    needsFullMedia,
    fullMediaLoading,
    fullMediaError:
      fullMediaError?.postKey === postKey ? fullMediaError.message : null,
    retry: () => setDetailAttempt((value) => value + 1)
  };
}

/** The info rows a post has only when its site reports them. */
const optionalInfoRows = (post: ExplorePost): [string, React.ReactNode][] => [
  ...(post.uploader
    ? ([['Uploader', post.uploader]] as [string, React.ReactNode][])
    : []),
  ...(post.createdAt
    ? ([['Posted', formatDateTime(post.createdAt)]] as [
        string,
        React.ReactNode
      ][])
    : []),
  ...(post.rating
    ? ([['Rating', ratingLabel(post.rating, post.engine)]] as [
        string,
        React.ReactNode
      ][])
    : []),
  ...(post.score !== null
    ? ([['Score', String(post.score)]] as [string, React.ReactNode][])
    : []),
  ...(post.favCount !== null
    ? ([['Favorites', String(post.favCount)]] as [string, React.ReactNode][])
    : []),
  ...(post.width && post.height
    ? ([['Size', `${post.width}×${post.height}`]] as [
        string,
        React.ReactNode
      ][])
    : []),
  ...(post.fileExt || post.fileSize
    ? ([
        [
          'Type',
          [post.fileExt?.toUpperCase(), formatBytes(post.fileSize)]
            .filter(Boolean)
            .join(' · ')
        ]
      ] as [string, React.ReactNode][])
    : [])
];

/** The open post's picture or video, or why there is none. */
export function PostMedia({
  post,
  postKey,
  mediaUrl,
  isVideo,
  online,
  videoSkipSeconds,
  videoRef
}: {
  post: ExplorePost;
  postKey: string;
  mediaUrl: string | null;
  isVideo: boolean;
  online: boolean;
  videoSkipSeconds: number;
  videoRef: React.RefObject<HTMLVideoElement | null>;
}) {
  if (mediaUrl === null) {
    return (
      <div className="text-muted-foreground text-sm p-4">
        This post has no viewable media.
      </div>
    );
  }
  if (isVideo) {
    return (
      // Keyed by post so React remounts rather than swapping src on a
      // playing element, which would keep the previous frame up.
      <ExploreVideo
        key={postKey}
        siteName={post.siteName}
        sourceUrl={post.sourceUrl}
        src={mediaUrl}
        skipSeconds={videoSkipSeconds}
        className="file-detail-media"
        playsInline
        preload="metadata"
        poster={post.previewUrl ? mediaSrc(post.previewUrl) : undefined}
        // `volume` is a DOM property, not an attribute, so React
        // cannot set it declaratively. Shared with the gallery
        // player, so a level set on either carries to the other.
        ref={(element) => {
          videoRef.current = element;
          if (!element) return;
          const sound = readVideoSound();
          element.volume = sound.volume;
          element.muted = sound.muted;
        }}
        onVolumeChange={(event) => {
          const { volume, muted } = event.currentTarget;
          writeVideoSound({ volume, muted });
        }}
        onTimeUpdate={(event) => rewindVideoBeforeEnd(event.currentTarget)}
        onEnded={(event) => restartVideoLoop(event.currentTarget)}
      />
    );
  }
  return (
    <RemoteImage
      key={postKey}
      src={mediaUrl}
      alt={`Post ${post.remoteId} on ${post.siteName}`}
      className="file-detail-media"
      referrerPolicy="origin"
      fallback={
        <div className="text-muted-foreground text-sm p-4">
          {online
            ? "This post's media could not be loaded."
            : 'This picture is not saved on this device. It loads when you reconnect.'}
        </div>
      }
      removed={post.siteId === LIBRARY_SITE_ID ? undefined : {
        post,
        fallback: <div className="text-muted-foreground text-sm p-4">{post.siteName} removed this post.</div>
      }}
    />
  );
}

/** FurAffinity's full file, asked for after the post opens: loading, or why it failed. */
export function FullMediaStatus({
  loading,
  error,
  onRetry
}: {
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  return (
    <div className="file-detail-section mb-4" role="status">
      {loading ? (
        <span className="text-muted-foreground text-sm">
          Loading full-resolution image…
        </span>
      ) : error ? (
        <div className="flex items-center gap-3">
          <span className="text-destructive text-sm">
            Full-resolution image failed: {error}
          </span>
          <button
            className="btn btn-outline-light btn-sm"
            type="button"
            onClick={onRetry}
          >
            Retry
          </button>
        </div>
      ) : null}
    </div>
  );
}

function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <div className="file-detail-section-head">
      <div className="uppercase font-semibold file-detail-section-title">
        {children}
      </div>
    </div>
  );
}

export function PostTagsSection({
  groups,
  siteName,
  onSelectTag
}: {
  groups: TagGroup[];
  siteName: string;
  onSelectTag: (tag: string, category: string) => void;
}) {
  return (
    <>
      <div className="file-detail-section-divider" />
      <div className="file-detail-tags file-detail-section mb-4">
        <SectionTitle>Tags</SectionTitle>
        <TagPills
          groups={groups}
          sourceSummary={siteName}
          emptyLabel="This post carries no tags."
          onSelectTag={onSelectTag}
        />
      </div>
    </>
  );
}

/** The post number, linking to the post on its site, and a button that copies the link. */
function PostLink({ post, copied, onCopy }: { post: ExplorePost; copied: boolean; onCopy: () => void }) {
  return (
    <span className="inline-flex items-center gap-1">
      <a
        href={post.sourceUrl}
        target="_blank"
        rel="noreferrer noopener"
        className="btn btn-link btn-sm p-0 align-baseline"
      >
        #{post.remoteId}
      </a>
      <button
        type="button"
        className="btn btn-link btn-sm p-0"
        aria-label={copied ? 'Post link copied' : 'Copy post link'}
        title={copied ? 'Copied' : 'Copy post link'}
        onClick={onCopy}
      >
        {copied ? (
          <Check className="size-3.5" aria-hidden="true" />
        ) : (
          <Copy className="size-3.5" aria-hidden="true" />
        )}
      </button>
    </span>
  );
}

/** Copying the post link, remembered per link so the check mark leaves with the post. */
export function useCopiedPostLink(sourceUrl: string) {
  const [copiedUrl, setCopiedUrl] = useState<string | null>(null);
  const noteCopied = () => {
    setCopiedUrl(sourceUrl);
    toast.success('Post link copied');
  };
  const copy = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(sourceUrl);
      noteCopied();
    } catch {
      toast.error('Could not copy the post link');
    }
  };
  return { copied: copiedUrl === sourceUrl, copy, noteCopied };
}

export function PostInfoSection({
  post,
  tagCount,
  active,
  copied,
  onCopy
}: {
  post: ExplorePost;
  tagCount: number;
  active: boolean;
  copied: boolean;
  onCopy: () => void;
}) {
  const infoRows: [string, React.ReactNode][] = [
    ['Site', post.siteName],
    ['Post', <PostLink key="post-link" post={post} copied={copied} onCopy={onCopy} />],
    ...optionalInfoRows(post),
    ['Tags', String(tagCount)]
  ];
  return (
    <>
      <div className="file-detail-section-divider" />
      <div className="file-detail-section mb-4">
        <SectionTitle>File info</SectionTitle>
        {/* The rows e621 puts on a post page, minus the ones no other
            booru reports. A row whose engine sends nothing is dropped
            rather than printed as "unknown". */}
        {active ? (
          <div className="file-detail-info text-muted-foreground text-sm">
            {infoRows.map(([label, value]) => (
              <React.Fragment key={label}>
                <span className="font-semibold file-detail-label">
                  {label}:
                </span>{' '}
                {value}
                <br />
              </React.Fragment>
            ))}
          </div>
        ) : null}
      </div>
    </>
  );
}
