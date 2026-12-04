import type { LucideIcon } from 'lucide-react';
import { ChevronLeft, Maximize, Minimize } from 'lucide-react';
import React from 'react';
import { createPortal } from 'react-dom';

import { formatStarCooldown, useNow } from './star';
import {
  fileTypeFromPath,
  formatDateTime,
  formatDuration,
  formatSizeMb
} from './utils';

import type { FileItem, FileSiteInfo } from '@/api';
import { ratingLabel } from '@/features/explore/rating';
import { withShortcutHint } from '@/features/shortcuts/shortcuts';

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
