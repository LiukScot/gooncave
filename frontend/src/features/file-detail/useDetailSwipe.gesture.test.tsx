// @vitest-environment happy-dom

import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useDetailSwipe } from './useDetailSwipe';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

function Frame({ canNext = true, onCommit = vi.fn() }: { canNext?: boolean; onCommit?: (delta: -1 | 1) => void }) {
  const swipe = useDetailSwipe({
    open: true,
    itemKey: 'post',
    canPrev: true,
    canNext,
    onCommit
  });
  return (
    <div
      ref={swipe.frameRef}
      id="frame"
      data-offset={swipe.offset}
      onTouchStart={swipe.onTouchStart}
      onTouchEnd={swipe.onTouchEnd}
    >
      <input id="seek" type="range" aria-label="Seek" />
      <div id="picture" />
    </div>
  );
}

const touch = (target: Element, type: string, clientX: number) =>
  act(() => {
    const event = new Event(type, { bubbles: true, cancelable: true });
    Object.assign(event, { touches: [{ clientX, clientY: 400 }] });
    target.dispatchEvent(event);
  });

const mount = (frame: React.ReactElement) => {
  const container = document.body.appendChild(document.createElement('div'));
  act(() => {
    root = createRoot(container);
    root.render(frame);
  });
};

it('moves to the next item once a long swipe left has slid away', () => {
  vi.useFakeTimers();
  const onCommit = vi.fn();
  mount(<Frame onCommit={onCommit} />);
  const picture = document.querySelector('#picture')!;
  touch(picture, 'touchstart', 300);
  touch(picture, 'touchmove', 100);
  expect(document.querySelector<HTMLElement>('#frame')!.dataset.offset).toBe('-200');
  // The picture under the finger is replaced mid-swipe; its release still counts.
  picture.remove();
  touch(picture, 'touchmove', 80);
  expect(document.querySelector<HTMLElement>('#frame')!.dataset.offset).toBe('-220');
  touch(picture, 'touchend', 80);
  expect(onCommit).not.toHaveBeenCalled();
  act(() => vi.runAllTimers());
  expect(onCommit).toHaveBeenCalledWith(1);
  vi.useRealTimers();
});

it('snaps back from the last item', () => {
  vi.useFakeTimers();
  const onCommit = vi.fn();
  mount(<Frame canNext={false} onCommit={onCommit} />);
  const frame = document.querySelector<HTMLElement>('#frame')!;
  touch(frame, 'touchstart', 300);
  touch(frame, 'touchmove', 100);
  expect(Number(frame.dataset.offset)).toBeCloseTo(-56);
  touch(frame, 'touchend', 100);
  act(() => vi.runAllTimers());
  expect(onCommit).not.toHaveBeenCalled();
  expect(frame.dataset.offset).toBe('0');
  vi.useRealTimers();
});

it('forgets a gesture whose release an edge swipe swallowed', () => {
  const container = document.body.appendChild(document.createElement('div'));
  act(() => {
    root = createRoot(container);
    root.render(<Frame />);
  });
  const frame = document.querySelector<HTMLElement>('#frame')!;
  const seek = document.querySelector('#seek')!;
  touch(frame, 'touchstart', 4);
  // No touchend: the edge swipe stopped it at the document. A slider keeps its own drag.
  touch(seek, 'touchstart', 200);
  touch(seek, 'touchmove', 100);
  expect(frame.dataset.offset).toBe('0');
});

it('does not move to the next item when the view closes mid-slide', () => {
  vi.useFakeTimers();
  const onCommit = vi.fn();
  mount(<Frame onCommit={onCommit} />);
  const picture = document.querySelector('#picture')!;
  touch(picture, 'touchstart', 300);
  touch(picture, 'touchmove', 100);
  touch(picture, 'touchend', 100);
  act(() => root?.unmount());
  root = null;
  act(() => vi.runAllTimers());
  expect(onCommit).not.toHaveBeenCalled();
  vi.useRealTimers();
});

it('rests on the next placeholder while its page loads, and slides back when nothing came', () => {
  vi.useFakeTimers();
  let finishWaiting: (() => void) | undefined;
  function LoadingFrame() {
    const [waiting, setWaiting] = useState(false);
    finishWaiting = () => setWaiting(false);
    const swipe = useDetailSwipe({
      open: true,
      itemKey: 'post',
      canPrev: true,
      canNext: true,
      nextPending: true,
      waiting,
      onCommit: () => setWaiting(true)
    });
    return <div ref={swipe.frameRef} id="frame" data-offset={swipe.offset} onTouchStart={swipe.onTouchStart} onTouchEnd={swipe.onTouchEnd} />;
  }
  mount(<LoadingFrame />);
  const frame = document.querySelector<HTMLElement>('#frame')!;
  const restingOffset = () => Number(frame.dataset.offset);
  touch(frame, 'touchstart', 300);
  touch(frame, 'touchmove', 20);
  touch(frame, 'touchend', 20);
  act(() => vi.runAllTimers());
  expect(restingOffset()).toBeLessThan(0);

  act(() => finishWaiting?.());
  act(() => vi.runAllTimers());
  expect(restingOffset()).toBe(0);
  vi.useRealTimers();
});
