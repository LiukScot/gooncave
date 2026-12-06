import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { TouchEventHandler } from 'react';

type SwipeAxis = 'idle' | 'x' | 'y';

/** How long the snap-back / hand-off animation runs, matching app.css. */
const SLIDE_MS = 220;

/**
 * Reads `--file-detail-swipe-gap` (see app.css), the space the track leaves
 * between panels. A committed swipe has to travel a panel *and* the gap, or
 * it lands the neighbour short by it.
 */
const swipeGap = (frame: Element | null): number =>
  frame
    ? parseFloat(
        getComputedStyle(frame).getPropertyValue('--file-detail-swipe-gap')
      ) || 0
    : 0;

/** The frame's width, the window's when it has none yet, and never 0 so ratios of it stay finite. */
export const frameWidth = (frame: HTMLElement | null): number =>
  frame?.clientWidth || window.innerWidth || 1;

/**
 * Whether a finished gesture moves to a neighbour, and which way.
 *
 * A swipe counts either by distance — 22% of the frame, capped at 140px so a
 * tablet does not ask for an arm's length — or by being flung: a short but
 * fast flick is how the gesture reads on a phone held one-handed. A fling
 * has to clear 28px, far enough that a tap with a shaky thumb is not one,
 * and 0.45 px/ms, about three times the speed of a deliberate drag.
 *
 * @param dx horizontal travel in px, positive when moving right (= previous)
 * @param elapsedMs duration of the gesture, never zero
 * @param width the frame's width in px
 * @returns -1 for the previous item, 1 for the next, 0 to snap back
 */
const SWIPE_FRACTION = 0.22;
const SWIPE_MAX_DISTANCE = 140;
const FLING_MIN_DISTANCE = 28;
const FLING_MIN_SPEED = 0.45;

/** Travel before a gesture is committed to an axis, on whichever axis leads. */
const AXIS_THRESHOLD = 8;
/**
 * How far the horizontal component has to lead the vertical one before the
 * gesture counts as a swipe rather than a scroll.
 *
 * Tuned on a phone, so it is a knob rather than a derivation. It used to be
 * 1.15, which reads 10px across against 8px up as "clearly horizontal" — and
 * a thumb flicking up the page arcs sideways by about that much. The page
 * then stopped scrolling (a swipe calls preventDefault) and the picture slid
 * back into place on release. Vertical wins ties: refusing an ambiguous swipe
 * costs one repeated gesture, refusing a scroll costs the whole page.
 */
const AXIS_DOMINANCE = 2;

/**
 * Which axis a gesture has committed to, from its travel so far.
 *
 * @param dx horizontal travel in px, signed
 * @param dy vertical travel in px, signed
 * @returns 'idle' while neither axis has moved far enough to tell
 */
export const swipeAxis = (dx: number, dy: number): SwipeAxis => {
  const across = Math.abs(dx);
  const along = Math.abs(dy);
  if (across < AXIS_THRESHOLD && along < AXIS_THRESHOLD) return 'idle';
  return across >= AXIS_THRESHOLD && across > along * AXIS_DOMINANCE
    ? 'x'
    : 'y';
};

export const swipeVerdict = (
  dx: number,
  elapsedMs: number,
  width: number
): -1 | 0 | 1 => {
  const velocity = dx / Math.max(1, elapsedMs);
  const distance = Math.min(SWIPE_MAX_DISTANCE, width * SWIPE_FRACTION);
  const flung =
    Math.abs(dx) > FLING_MIN_DISTANCE && Math.abs(velocity) > FLING_MIN_SPEED;
  if (dx > distance || (flung && dx > 0)) return -1;
  if (dx < -distance || (flung && dx < 0)) return 1;
  return 0;
};

/**
 * How far the track follows a finger: all the way towards a neighbour, about a
 * quarter of the way past an end of the list, so the end reads as a wall.
 */
export const followOffset = (dx: number, canPrev: boolean, canNext: boolean): number =>
  (dx > 0 && !canPrev) || (dx < 0 && !canNext) ? dx * 0.28 : dx;

/** The neighbour a finished swipe moves to, or null when it snaps back. */
export const swipeTarget = (
  verdict: -1 | 0 | 1,
  canPrev: boolean,
  canNext: boolean
): -1 | 1 | null => {
  if (verdict === -1 && canPrev) return -1;
  if (verdict === 1 && canNext) return 1;
  return null;
};

/**
 * Keeps a touch reporting after the element it started on leaves the page.
 * A touch reports to that element only, and a preview becoming the full
 * picture removes it under the finger: its events then reach neither the frame
 * nor React's root, so the picture would stay where the finger left it.
 *
 * @returns a function that stops listening
 */
export const followTouchesOf = (
  target: HTMLElement,
  onMove: (event: globalThis.TouchEvent) => void,
  onEnd: () => void
): (() => void) => {
  const move = (moved: globalThis.TouchEvent) => {
    if (!target.isConnected) onMove(moved);
  };
  target.addEventListener('touchmove', move, { passive: false });
  target.addEventListener('touchend', onEnd);
  target.addEventListener('touchcancel', onEnd);
  return () => {
    target.removeEventListener('touchmove', move);
    target.removeEventListener('touchend', onEnd);
    target.removeEventListener('touchcancel', onEnd);
  };
};

type Gesture = {
  active: boolean;
  startX: number;
  startY: number;
  lastX: number;
  startedAt: number;
  axis: SwipeAxis;
};

const idleGesture = (): Gesture => ({
  active: false,
  startX: 0,
  startY: 0,
  lastX: 0,
  startedAt: 0,
  axis: 'idle'
});

/** A gesture just begun at `touch`, its axis not decided yet. */
const startedGesture = (touch: { clientX: number; clientY: number }, at: number): Gesture => ({
  active: true,
  startX: touch.clientX,
  startY: touch.clientY,
  lastX: touch.clientX,
  startedAt: at,
  axis: 'idle'
});

/** One pending end-of-slide callback: starting another replaces it, and unmounting drops it. */
function useSlideTimer() {
  const timerRef = useRef<number | null>(null);
  const clear = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);
  const after = useCallback((done: () => void) => {
    clear();
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      done();
    }, SLIDE_MS);
  }, [clear]);
  return { clear, after };
}

const TEXT_FIELD =
  'input:not([type]), input[type="text"], input[type="search"], textarea';

export const blocksDetailSwipeStart = (target: HTMLElement | null): boolean => {
  // A text field needs a drag only while it is being typed in, to move the
  // caret; a picker needs a tap, never a drag.
  const textField = target?.closest(TEXT_FIELD);
  if (textField) return textField === document.activeElement;
  if (target?.closest('select')) return false;
  // A link keeps its tap: the browser drops the click once the finger moves.
  if (target?.closest('input, label')) return true;
  // A finger on a magnified picture moves around in it (useMediaZoom).
  if (target?.closest('.file-detail-media-wrap.is-zoomed')) return true;
  // The related-posts row keeps a touch only when it has something to scroll.
  const relations = target?.closest<HTMLElement>('.file-detail-relations');
  return Boolean(relations && relations.scrollWidth > relations.clientWidth);
};

export type DetailSwipe = {
  /** Goes on the element the gesture is measured against (the frame). */
  frameRef: React.RefObject<HTMLDivElement | null>;
  /** Pixels the track has followed the finger. */
  offset: number;
  /** The track is animating, so it must not follow a new touch yet. */
  transitioning: boolean;
  /** A horizontal swipe is in progress: the page must not scroll under it. */
  locked: boolean;
  onTouchStart: TouchEventHandler<HTMLDivElement>;
  onTouchEnd: () => void;
};

/**
 * The horizontal swipe that moves a detail view to its neighbour.
 *
 * The gesture only ever reports; the caller decides what "the neighbour" is
 * and switches to it from `onCommit`, which fires once the slide has finished
 * so the picture is already off-screen when the content changes.
 *
 * `canPrev` / `canNext` are the ends of the list: a swipe towards a missing
 * neighbour is rubber-banded instead of committed.
 */
export function useDetailSwipe({
  open,
  itemKey,
  canPrev,
  canNext,
  nextPending = false,
  waiting = false,
  onCommit
}: {
  open: boolean;
  /** Identifies the current item; a change resets any gesture in flight. */
  itemKey: string | null;
  canPrev: boolean;
  canNext: boolean;
  /** The next item is not loaded yet: a swipe to it stays on its placeholder until it arrives. */
  nextPending?: boolean;
  /** The step to the pending next item is still loading. */
  waiting?: boolean;
  onCommit: (delta: -1 | 1) => void;
}): DetailSwipe {
  const [offset, setOffset] = useState(0);
  const [transitioning, setTransitioning] = useState(false);
  const [locked, setLocked] = useState(false);
  /** The track rests on the next item's placeholder while its page loads. */
  const [held, setHeld] = useState(false);

  const frameRef = useRef<HTMLDivElement | null>(null);
  const { clear: clearTimer, after: afterSlide } = useSlideTimer();
  const stopFollowingTouchedRef = useRef<(() => void) | null>(null);
  const gestureRef = useRef<Gesture>(idleGesture());

  const stopFollowingTouched = useCallback(() => {
    stopFollowingTouchedRef.current?.();
    stopFollowingTouchedRef.current = null;
  }, []);

  const reset = useCallback(() => {
    clearTimer();
    stopFollowingTouched();
    gestureRef.current = idleGesture();
    setLocked(false);
    setTransitioning(false);
    setHeld(false);
    setOffset(0);
  }, [clearTimer, stopFollowingTouched]);

  // A layout effect: a held track still sits one stride over, and painting the new item there
  // would flash the item after it.
  useLayoutEffect(() => {
    reset();
  }, [reset, itemKey]);

  useEffect(
    () => () => {
      clearTimer();
      stopFollowingTouched();
    },
    [clearTimer, stopFollowingTouched]
  );

  const settle = useCallback(() => {
    setTransitioning(true);
    setOffset(0);
    afterSlide(() => setTransitioning(false));
  }, [afterSlide]);

  const commit = useCallback(
    (delta: -1 | 1) => {
      const stride = frameWidth(frameRef.current) + swipeGap(frameRef.current);
      const holds = delta > 0 && nextPending;
      setTransitioning(true);
      setOffset(delta < 0 ? stride : -stride);
      afterSlide(() => {
        setTransitioning(false);
        onCommit(delta);
        if (holds) setHeld(true);
        else setOffset(0);
      });
    },
    [afterSlide, nextPending, onCommit]
  );

  // The page came in empty or failed: slide back to the item still open.
  useEffect(() => {
    if (!held || waiting) return;
    setHeld(false);
    settle();
  }, [held, settle, waiting]);

  const onTouchStart = useCallback<TouchEventHandler<HTMLDivElement>>(
    (event) => {
      // An edge swipe swallows the release of the gesture it took over.
      const interrupted = gestureRef.current.active && gestureRef.current.axis === 'x';
      gestureRef.current.active = false;
      // A second finger turns a swipe into a pinch: put the picture back.
      if (interrupted && event.touches.length > 1) {
        setLocked(false);
        settle();
      }
      if (transitioning || held || event.touches.length !== 1) return;
      const target = event.target as HTMLElement | null;
      if (blocksDetailSwipeStart(target)) return;
      clearTimer();
      gestureRef.current = startedGesture(event.touches[0], performance.now());
      setTransitioning(false);
      stopFollowingTouched();
      if (!target) return;
      stopFollowingTouchedRef.current = followTouchesOf(
        target,
        (moved) => onTouchMoveRef.current(moved),
        () => onTouchEndRef.current()
      );
    },
    [clearTimer, held, settle, stopFollowingTouched, transitioning]
  );

  const onTouchMove = useCallback(
    (event: globalThis.TouchEvent) => {
      const gesture = gestureRef.current;
      if (!gesture.active || event.touches.length !== 1) return;
      const touch = event.touches[0];
      const dx = touch.clientX - gesture.startX;
      const dy = touch.clientY - gesture.startY;
      gesture.lastX = touch.clientX;
      if (gesture.axis === 'idle') {
        gesture.axis = swipeAxis(dx, dy);
        if (gesture.axis === 'idle') return;
      }
      if (gesture.axis !== 'x') return;
      setLocked(true);
      event.preventDefault();
      setTransitioning(false);
      setOffset(followOffset(dx, canPrev, canNext));
    },
    [canNext, canPrev]
  );

  // React registers `touchmove` on its root as a passive listener, so the
  // preventDefault() above is ignored there and the page keeps scrolling
  // vertically mid-swipe. Bind it natively instead. The handler is read
  // through a ref so a new callback identity does not detach the listener in
  // the middle of a gesture.
  const onTouchMoveRef = useRef(onTouchMove);
  onTouchMoveRef.current = onTouchMove;

  useEffect(() => {
    const frame = frameRef.current;
    if (!open || !frame) return;
    const handler = (event: globalThis.TouchEvent) =>
      onTouchMoveRef.current(event);
    frame.addEventListener('touchmove', handler, { passive: false });
    return () => frame.removeEventListener('touchmove', handler);
  }, [open]);

  const onTouchEnd = useCallback(() => {
    stopFollowingTouched();
    const gesture = gestureRef.current;
    if (!gesture.active) return;
    gesture.active = false;
    setLocked(false);
    if (gesture.axis !== 'x') {
      gesture.axis = 'idle';
      return;
    }
    const verdict = swipeVerdict(
      gesture.lastX - gesture.startX,
      performance.now() - gesture.startedAt,
      frameWidth(frameRef.current)
    );
    const target = swipeTarget(verdict, canPrev, canNext);
    if (target === null) settle();
    else commit(target);
  }, [canNext, canPrev, commit, settle, stopFollowingTouched]);
  const onTouchEndRef = useRef(onTouchEnd);
  onTouchEndRef.current = onTouchEnd;

  // Memoised: callers put this object in their own dependency lists, and a
  // fresh identity every render would make everything downstream of it
  // recompute on every render.
  return useMemo(
    () => ({
      frameRef,
      offset,
      transitioning,
      locked,
      onTouchStart,
      onTouchEnd
    }),
    [locked, offset, onTouchEnd, onTouchStart, transitioning]
  );
}

/**
 * Freezes the page behind a detail view: the document must not scroll under
 * a fullscreen picture, nor sideways-scroll while a swipe is in flight.
 */
export function useBodyScrollLock(active: boolean): void {
  useEffect(() => {
    if (!active) return;
    const bodyStyle = document.body.style;
    const htmlStyle = document.documentElement.style;
    const prevBody = {
      overflow: bodyStyle.overflow,
      overscrollBehavior: bodyStyle.overscrollBehavior
    };
    const prevHtml = {
      overflow: htmlStyle.overflow,
      overscrollBehavior: htmlStyle.overscrollBehavior
    };
    bodyStyle.overflow = 'hidden';
    bodyStyle.overscrollBehavior = 'none';
    htmlStyle.overflow = 'hidden';
    htmlStyle.overscrollBehavior = 'none';
    return () => {
      bodyStyle.overflow = prevBody.overflow;
      bodyStyle.overscrollBehavior = prevBody.overscrollBehavior;
      htmlStyle.overflow = prevHtml.overflow;
      htmlStyle.overscrollBehavior = prevHtml.overscrollBehavior;
    };
  }, [active]);
}
