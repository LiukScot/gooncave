import type { LucideIcon } from 'lucide-react';
import { Ban, ChevronLeft, Maximize, Minimize, UserRound } from 'lucide-react';
import React from 'react';
import { createPortal } from 'react-dom';

import type { TagEntry, TagGroup } from './fileDetailTypes';
import { sortTagGroups, withImpliedTags } from './sections';
import { formatStarCooldown, useNow } from './star';
import {
  fileTypeFromPath,
  formatDateTime,
  formatDuration,
  formatSizeMb
} from './utils';

import type { FileItem, FileSiteInfo, RelatedPost } from '@/api';
import { FoldedBox } from '@/components/FoldedBox';
import { ratingLabel } from '@/features/explore/rating';
import { RemoteImage } from '@/features/explore/RemoteImage';
import { subscriptionActionState } from '@/features/explore/subscriptionFeed';
import { normalizeTag } from '@/features/settings/blacklist';
import { withShortcutHint } from '@/features/shortcuts/shortcuts';
import { useBlacklistSettings, useSubscriptionTags } from '@/hooks/settings';

/**
 * The tag pills and match cards, shared by the detail panel and the swipe
 * preview. The preview passes no handlers and gets the same list without the
 * remove controls; keeping one copy is what stops the two drifting.
 */

/**
 * One of the controls that float on top of the media: the back button, and
 * the star / delete / favourite buttons beside the picture.
 * Shared so the gallery's detail view and explore's cannot drift apart.
 */
export function OverlayButton({
  icon: Icon,
  label,
  title,
  onClick,
  className,
  disabled,
  busy,
  /** Set only for a toggle, where it also drives `aria-pressed`. */
  on
}: {
  icon: LucideIcon;
  /** Accessible name. Keep it short and unique on the page. */
  label: string;
  /** Tooltip, when there is more to say than the name. Defaults to it. */
  title?: string;
  onClick: () => void;
  className?: string;
  disabled?: boolean;
  busy?: boolean;
  on?: boolean;
}): React.ReactElement {
  return (
    <button
      type="button"
      className={[
        'file-detail-overlay-btn',
        className,
        on ? 'is-on' : null
      ]
        .filter(Boolean)
        .join(' ')}
      onClick={onClick}
      disabled={disabled}
      aria-busy={busy}
      aria-pressed={on}
      aria-label={label}
      title={title ?? label}
    >
      <Icon className="file-detail-overlay-icon" aria-hidden="true" />
      {/* Shown only as a row of the actions panel; in the corner the icon stands alone. */}
      <span className="file-detail-overlay-label" aria-hidden="true">{label}</span>
    </button>
  );
}

export function FullscreenButton({
  fullscreen,
  shortcut,
  onToggle
}: {
  fullscreen: boolean;
  shortcut: string;
  onToggle: () => void;
}): React.ReactElement {
  const label = fullscreen ? 'Exit fullscreen' : 'View fullscreen';
  return (
    <OverlayButton
      className="file-detail-fullscreen-btn"
      icon={fullscreen ? Minimize : Maximize}
      label={label}
      title={withShortcutHint(label, shortcut)}
      onClick={onToggle}
    />
  );
}

/**
 * The way back as a link in the desktop window's bar, beside the window buttons. The bar is fixed
 * to the window, so it is drawn on the page itself: inside the sliding track `position: fixed`
 * would follow the track. Hidden outside the desktop window, where the picture's corner has it.
 */
export function WindowBarBack({ label, onClick }: { label: string; onClick: () => void }): React.ReactElement {
  return createPortal(
    <button type="button" className="btn btn-link window-bar-back" onClick={onClick}>
      <ChevronLeft className="size-4" aria-hidden="true" />
      {label}
    </button>,
    document.body
  );
}

/**
 * The FILE INFO list. Rendered from the file itself so the panel and the
 * preview cannot end up listing different rows — a row added to one and not
 * the other made the block jump by its own height the moment a swipe landed.
 */
export function FileInfoList({
  file,
  siteInfo = null,
  starsEnabled,
  testId
}: {
  file: FileItem;
  /** What the booru said about the post this file came from, when it is known. */
  siteInfo?: FileSiteInfo | null;
  starsEnabled: boolean;
  /** Set by the panel only, so tests never match the preview copies. */
  testId?: string;
}): React.ReactElement {
  const cooldown = formatStarCooldown(file.nextStarAt, useNow(60_000));
  // The site's score is the site's; GoonCave's own count is its stars.
  const site: [string, string][] = siteInfo
    ? [
        ...(siteInfo.uploader ? [['Uploader', siteInfo.uploader] as [string, string]] : []),
        ...(siteInfo.postedAt
          ? [['Posted', formatDateTime(siteInfo.postedAt)] as [string, string]]
          : []),
        ...(siteInfo.rating
          ? [['Rating', ratingLabel(siteInfo.rating, siteInfo.engine)] as [string, string]]
          : []),
        ...(siteInfo.score !== undefined
          ? [['Score (site)', String(siteInfo.score)] as [string, string]]
          : []),
        ...(siteInfo.favorites !== undefined
          ? [['Favorites', String(siteInfo.favorites)] as [string, string]]
          : [])
      ]
    : [];
  return (
    <div className="file-detail-info text-muted-foreground text-sm">
      {file.durationMs ? (
        <>
          <span className="font-semibold file-detail-label">Duration:</span>{' '}
          {formatDuration(file.durationMs)}
          <br />
        </>
      ) : null}
      <span className="font-semibold file-detail-label">Type:</span>{' '}
      {fileTypeFromPath(file.path, file.mediaType)}
      <br />
      <span className="font-semibold file-detail-label">Size:</span>{' '}
      {formatSizeMb(file.sizeBytes)}
      {file.width && file.height ? ` (${file.width}×${file.height})` : ''}
      <br />
      <span className="font-semibold file-detail-label">Added:</span>{' '}
      {formatDateTime(file.createdAt)}
      {site.map(([label, value]) => (
        <React.Fragment key={label}>
          <br />
          <span className="font-semibold file-detail-label">{label}:</span> {value}
        </React.Fragment>
      ))}
      {starsEnabled ? (
        <>
          <br />
          <span className="font-semibold file-detail-label">Stars:</span>{' '}
          <span data-test-id={testId} className="file-detail-star-count">
            {file.stars}
          </span>
          {cooldown ? <span data-test-id="star-cooldown-info"> · can get a star again in {cooldown}</span> : null}
        </>
      ) : null}
    </div>
  );
}

export function TagPills({
  groups,
  implied,
  sourceSummary,
  emptyLabel = 'No tags yet.',
  editing = false,
  onRemoveTag,
  onSelectTag
}: {
  groups: readonly TagGroup[];
  /** Tags derived from the stored ones; shown apart and never removable. */
  implied?: readonly string[];
  sourceSummary: string;
  emptyLabel?: string;
  /** Pen mode: every pill grows a remove control. */
  editing?: boolean;
  onRemoveTag?: (entry: TagEntry) => void;
  onSelectTag?: (tag: string, category: string) => void;
}): React.ReactElement {
  // Sorted here, where every tag list passes: the callers build their
  // groups in different ways, and implied tags can add a group at the end.
  const shown = sortTagGroups(
    implied ? withImpliedTags(groups, implied) : groups
  );
  const subscriptionTags = useSubscriptionTags();
  const subscribedTags = [
    ...(subscriptionTags.data?.tags ?? []),
    ...(subscriptionTags.data?.artists ?? [])
  ];
  const blacklist = useBlacklistSettings();
  const renderGroup = (group: TagGroup) => (
    <div key={group.category} className="mb-2">
      <div
        className="text-sm font-semibold uppercase mb-1 file-detail-subtitle file-tag-heading"
        data-category={group.category}
      >
        {group.category}
      </div>
      <div className="flex flex-wrap gap-2">
        {group.tags.map((tag) => {
          const sources = Array.from(tag.sources).join(', ');
          const scoreText =
            tag.score !== null ? `score ${tag.score}` : 'score n/a';
          const merged = tag.originals.length > 1;
          const title = tag.implied
            ? 'Implied by another tag on this file'
            : merged
              ? `${tag.originals.join(' + ')} • ${sources} • ${scoreText}`
              : `${sources} • ${scoreText}`;
          return (
            <span
              key={`${group.category}-${tag.tag}`}
              className="badge file-tag-pill"
              data-category={group.category}
              title={title}
            >
              {editing && onRemoveTag && !tag.implied ? (
                <button
                  className="btn btn-link btn-sm p-0 mr-2 file-tag-remove"
                  type="button"
                  onClick={() => onRemoveTag(tag)}
                  aria-label={`Remove ${tag.tag}`}
                >
                  ×
                </button>
              ) : null}
              {onSelectTag && !editing ? (
                <button
                  className="file-tag-select"
                  type="button"
                  onClick={() => onSelectTag(tag.tag, group.category)}
                >
                  {tag.tag}
                  {subscriptionActionState(tag.tag, subscribedTags).subscribed ? (
                    <UserRound size={12} aria-label="Subscribed" />
                  ) : null}
                  {blacklist.tags.includes(normalizeTag(tag.tag)) ? (
                    <Ban size={12} aria-label="Blacklisted" />
                  ) : null}
                </button>
              ) : (
                tag.tag
              )}
            </span>
          );
        })}
      </div>
    </div>
  );
  return (
    <FoldedBox maxHeight="64rem">
      {shown.length === 0 ? (
        <div className="text-muted-foreground text-sm">{emptyLabel}</div>
      ) : (
        shown.map(renderGroup)
      )}
      <div className="text-muted-foreground text-sm mt-2">
        <span className="file-detail-label">Sources:</span> {sourceSummary}
      </div>
    </FoldedBox>
  );
}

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
                      : post.localFileId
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
