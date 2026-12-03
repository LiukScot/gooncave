// @vitest-environment happy-dom

import { describe, expect, it, vi } from 'vitest';

import {
  blocksDetailSwipeStart,
  followOffset,
  followTouchesOf,
  frameWidth,
  swipeAxis,
  swipeTarget,
  swipeVerdict
} from './useDetailSwipe';

const WIDTH = 400;
/** 22% of WIDTH, the distance rule, well under the 140px cap. */
const SLOW = 1000;

describe('swipeVerdict', () => {
  it('ignores a drag that never leaves the current item', () => {
    expect(swipeVerdict(40, SLOW, WIDTH)).toBe(0);
    expect(swipeVerdict(-40, SLOW, WIDTH)).toBe(0);
  });

  it('moves back on a long drag to the right', () => {
    expect(swipeVerdict(120, SLOW, WIDTH)).toBe(-1);
  });

  it('moves on on a long drag to the left', () => {
    expect(swipeVerdict(-120, SLOW, WIDTH)).toBe(1);
  });

  it('takes a short fling as a full swipe', () => {
    expect(swipeVerdict(40, 50, WIDTH)).toBe(-1);
    expect(swipeVerdict(-40, 50, WIDTH)).toBe(1);
  });

  it('keeps a fling under the minimum distance as a tap', () => {
    expect(swipeVerdict(20, 20, WIDTH)).toBe(0);
  });

  it('caps the distance rule so a wide frame stays reachable', () => {
    expect(swipeVerdict(150, SLOW, 4000)).toBe(-1);
  });

  it('survives a zero-length gesture', () => {
    expect(swipeVerdict(0, 0, WIDTH)).toBe(0);
  });
});

describe('swipeAxis', () => {
  it('waits until one axis has moved far enough to tell', () => {
    expect(swipeAxis(0, 0)).toBe('idle');
    expect(swipeAxis(7, 7)).toBe('idle');
    expect(swipeAxis(-7, 7)).toBe('idle');
  });

  it('takes a clearly sideways drag as a swipe', () => {
    expect(swipeAxis(40, 9)).toBe('x');
    expect(swipeAxis(-40, 9)).toBe('x');
    expect(swipeAxis(9, 0)).toBe('x');
  });

  it('takes a clearly upward drag as a scroll', () => {
    expect(swipeAxis(0, -40)).toBe('y');
    expect(swipeAxis(3, 30)).toBe('y');
  });

  // Regression: a thumb flicking the page up arcs sideways, and the old rule
  // read 10px across against 8px up as a horizontal swipe. The scroll was
  // swallowed and the picture slid back on release.
  it('reads a thumb arc as a scroll, not a swipe', () => {
    expect(swipeAxis(10, -8)).toBe('y');
    expect(swipeAxis(12, -9)).toBe('y');
    expect(swipeAxis(-10, -8)).toBe('y');
  });

  it('never commits to x on horizontal travel under the threshold', () => {
    expect(swipeAxis(6, -30)).toBe('y');
  });
});

describe('blocksDetailSwipeStart', () => {
  const relationStrip = (scrollWidth: number, clientWidth: number) => {
    const strip = document.createElement('div');
    strip.className = 'file-detail-relations';
    Object.defineProperty(strip, 'scrollWidth', { value: scrollWidth });
    Object.defineProperty(strip, 'clientWidth', { value: clientWidth });
    return strip;
  };

  it('reserves related-post touches for scrolling, including card contents and gaps', () => {
    const strip = relationStrip(900, 400);
    for (let index = 0; index < 6; index += 1) {
      const card = document.createElement('button');
      card.disabled = index === 2;
      card.append(document.createElement('img'), document.createElement('span'));
      strip.append(card);
    }
    for (const target of [strip, ...strip.querySelectorAll<HTMLElement>('*')]) {
      expect(blocksDetailSwipeStart(target)).toBe(true);
    }
  });

  it('leaves the swipe to a related-post row that fits the screen', () => {
    const strip = relationStrip(400, 400);
    const card = document.createElement('button');
    strip.append(card);
    expect(blocksDetailSwipeStart(strip)).toBe(false);
    expect(blocksDetailSwipeStart(card)).toBe(false);
  });

  it('allows a detail swipe to begin over a button or a link', () => {
    expect(blocksDetailSwipeStart(document.createElement('button'))).toBe(
      false
    );
    const link = document.createElement('a');
    link.href = 'https://example.invalid/';
    link.append(document.createElement('span'));
    expect(blocksDetailSwipeStart(link)).toBe(false);
    expect(blocksDetailSwipeStart(link.firstElementChild as HTMLElement)).toBe(
      false
    );
  });

  it('still protects controls whose value changes while dragging', () => {
    const range = document.createElement('input');
    range.type = 'range';
    expect(blocksDetailSwipeStart(range)).toBe(true);
  });

  it('allows a detail swipe over the tag field and the category picker', () => {
    const field = document.createElement('input');
    field.type = 'text';
    const picker = document.createElement('select');
    document.body.append(field, picker);
    expect(blocksDetailSwipeStart(field)).toBe(false);
    expect(blocksDetailSwipeStart(picker)).toBe(false);
    field.remove();
    picker.remove();
  });

  it('leaves a drag to a text field while typing in it', () => {
    const field = document.createElement('input');
    field.type = 'text';
    document.body.append(field);
    field.focus();
    expect(blocksDetailSwipeStart(field)).toBe(true);
    field.remove();
  });
});

describe('followOffset', () => {
  it('follows the finger towards a neighbour', () => {
    expect(followOffset(100, true, true)).toBe(100);
    expect(followOffset(-100, true, true)).toBe(-100);
  });

  it('holds back past an end of the list', () => {
    expect(followOffset(100, false, true)).toBeCloseTo(28);
    expect(followOffset(-100, true, false)).toBeCloseTo(-28);
  });
});

describe('swipeTarget', () => {
  it('moves only towards a neighbour that exists', () => {
    expect(swipeTarget(-1, true, false)).toBe(-1);
    expect(swipeTarget(1, false, true)).toBe(1);
    expect(swipeTarget(-1, false, true)).toBeNull();
    expect(swipeTarget(1, true, false)).toBeNull();
    expect(swipeTarget(0, true, true)).toBeNull();
  });
});

describe('followTouchesOf', () => {
  const touchMove = () => new Event('touchmove') as unknown as globalThis.TouchEvent;

  it('reports moves only once the element has left the page, and every release', () => {
    const target = document.createElement('div');
    document.body.append(target);
    const onMove = vi.fn();
    const onEnd = vi.fn();
    const stop = followTouchesOf(target, onMove, onEnd);

    target.dispatchEvent(touchMove());
    expect(onMove).not.toHaveBeenCalled();
    target.remove();
    target.dispatchEvent(touchMove());
    expect(onMove).toHaveBeenCalledTimes(1);
    target.dispatchEvent(new Event('touchend'));
    target.dispatchEvent(new Event('touchcancel'));
    expect(onEnd).toHaveBeenCalledTimes(2);

    stop();
    target.dispatchEvent(touchMove());
    target.dispatchEvent(new Event('touchend'));
    expect(onMove).toHaveBeenCalledTimes(1);
    expect(onEnd).toHaveBeenCalledTimes(2);
  });
});

describe('frameWidth', () => {
  it('measures the frame, or the window before the frame has a width', () => {
    const frame = document.createElement('div');
    Object.defineProperty(frame, 'clientWidth', { value: 320 });
    expect(frameWidth(frame)).toBe(320);
    expect(frameWidth(document.createElement('div'))).toBe(window.innerWidth || 1);
    expect(frameWidth(null)).toBe(window.innerWidth || 1);
  });

  it('is never 0, so a swipe is a finite share of it', () => {
    vi.stubGlobal('innerWidth', 0);
    expect(frameWidth(null)).toBe(1);
    vi.unstubAllGlobals();
  });
});
