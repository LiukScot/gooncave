import { Clock, Star } from 'lucide-react';

import { OverlayButton } from './DetailSections';

/**
 * The star beside the file's actions. A cooldown takes its place as a clock, two buttons wide,
 * only while the star can be undone; after that the corner is free and File info says the time left.
 */
export function StarOverlay({
  starsEnabled,
  cooldownText,
  pending,
  busy,
  title,
  onGive
}: {
  starsEnabled: boolean;
  cooldownText: string | null;
  pending: boolean;
  busy: boolean;
  title: string;
  onGive: () => void;
}) {
  if (!starsEnabled || (cooldownText && !pending)) return null;
  if (cooldownText) {
    return (
      <div
        className="file-detail-overlay-btn file-detail-overlay-cooldown"
        role="group"
        aria-label="Star"
        title={`Can get a star again in ${cooldownText}`}
      >
        <Clock className="file-detail-overlay-icon" aria-hidden="true" />
        {cooldownText}
      </div>
    );
  }
  return (
    <div className="file-detail-overlay-group" role="group" aria-label="Star">
      <OverlayButton icon={Star} label="Give a star" title={title} disabled={busy} onClick={onGive} />
    </div>
  );
}

/** The undo capsule while a star is still inside its undo window. */
export function StarUndo({ onUndo }: { onUndo: () => void }) {
  return (
    <div className="floating-capsule file-detail-star-undo" role="status">
      <span>Star given</span>
      <button type="button" className="btn btn-link btn-sm p-0" onClick={onUndo}>
        Undo
      </button>
    </div>
  );
}

/** The previous and next arrows over the open file. */
export function NavArrows({
  peek,
  hasPrev,
  hasNext,
  prevTitle,
  nextTitle,
  onGo
}: {
  peek: boolean;
  hasPrev: boolean;
  hasNext: boolean;
  prevTitle: string;
  nextTitle: string;
  onGo: (delta: number) => void;
}) {
  const peekClass = peek ? ' file-detail-nav-peek' : '';
  return (
    <>
      <button
        className={`file-detail-nav file-detail-nav-left${peekClass}`}
        onClick={() => onGo(-1)}
        disabled={!hasPrev}
        aria-label="Previous"
        title={prevTitle}
      >
        ‹
      </button>
      <button
        className={`file-detail-nav file-detail-nav-right${peekClass}`}
        onClick={() => onGo(1)}
        disabled={!hasNext}
        aria-label="Next"
        title={nextTitle}
      >
        ›
      </button>
    </>
  );
}
