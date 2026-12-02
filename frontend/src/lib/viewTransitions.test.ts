// @vitest-environment happy-dom

import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { galleryTileImage, transitionView } from './viewTransitions';

type FakeAnimation = { effect: unknown; finished: Promise<void>; cancel: ReturnType<typeof vi.fn> };

const reducedMotion = (reduce: boolean) =>
  vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: reduce } as MediaQueryList);

/** An animation that ends when `end` is called, as long as one in the page. */
const animation = (): FakeAnimation & { end: () => void } => {
  let end = () => {};
  const finished = new Promise<void>((resolve) => { end = resolve; });
  return {
    effect: { getTiming: () => ({ duration: 300 }), getKeyframes: () => [{ easing: 'ease-out' }] },
    finished,
    cancel: vi.fn(),
    end
  };
};

const box = (left: number, top: number, width: number, height: number) =>
  ({ left, top, width, height, right: left + width, bottom: top + height, x: left, y: top }) as DOMRect;

let page: HTMLElement;

beforeEach(() => {
  page = document.createElement('div');
  page.className = 'page-shell';
  page.innerHTML = `
    <div class="grid"><img class="thumb" src="/a.jpg" loading="lazy"><video autoplay></video></div>
    <div class="kept-under-detail">grid kept</div>
    <p hidden>hidden</p>`;
  document.body.append(page);
});

afterEach(() => {
  // Ends a transition a test left running, so the next one starts clean.
  transitionView('detail-close', () => {});
  vi.restoreAllMocks();
  vi.useRealTimers();
  document.body.innerHTML = '';
});

const leaving = () => document.querySelector<HTMLElement>('.page-leaving');

it('names the picture of a tile by its file id', () => {
  expect(galleryTileImage('a"b')).toBe('.gallery-thumb[data-file-id="a\\"b"] img');
});

it('just updates when there is no page or the person asked for less motion', () => {
  reducedMotion(true);
  const update = vi.fn();
  transitionView('detail-close', update);
  expect(update).toHaveBeenCalledTimes(1);
  expect(leaving()).toBeNull();

  reducedMotion(false);
  page.remove();
  transitionView('detail-close', update);
  expect(update).toHaveBeenCalledTimes(2);
  expect(leaving()).toBeNull();
});

it('leaves a still copy of the page that sinks, then removes it once it has sunk', async () => {
  reducedMotion(false);
  const sink = animation();
  const copies: HTMLElement[] = [];
  vi.spyOn(HTMLElement.prototype, 'getAnimations').mockImplementation(function (this: HTMLElement) {
    copies.push(this);
    return [sink as unknown as Animation];
  });
  const update = vi.fn(() => { page.textContent = 'detail'; });
  transitionView('detail-close', update);

  const copy = leaving()!;
  expect(update).toHaveBeenCalledTimes(1);
  expect(copies).toEqual([copy]);
  expect(copy.classList.contains('is-sinking')).toBe(true);
  expect(copy.inert).toBe(true);
  expect(copy.getAttribute('aria-hidden')).toBe('true');
  expect(copy.textContent).not.toContain('hidden');
  expect(copy.textContent).not.toContain('grid kept');
  const picture = copy.querySelector('img')!;
  expect([picture.loading, picture.decoding]).toEqual(['eager', 'sync']);
  const video = copy.querySelector('video')!;
  expect([video.hasAttribute('autoplay'), video.preload]).toEqual([false, 'none']);

  sink.end();
  await sink.finished;
  await Promise.resolve();
  expect(leaving()).toBeNull();
  expect(sink.cancel).toHaveBeenCalled();
});

it('removes the copy after a while when the window never draws the animation', () => {
  vi.useFakeTimers();
  reducedMotion(false);
  vi.spyOn(HTMLElement.prototype, 'getAnimations').mockReturnValue([animation() as unknown as Animation]);
  transitionView('detail-close', () => {});
  expect(leaving()).not.toBeNull();
  vi.advanceTimersByTime(1500);
  expect(leaving()).toBeNull();
});

it('finishes the running change before starting the next', () => {
  reducedMotion(false);
  vi.spyOn(HTMLElement.prototype, 'getAnimations').mockReturnValue([animation() as unknown as Animation]);
  transitionView('detail-close', () => {});
  transitionView('detail-close', () => {});
  expect(document.querySelectorAll('.page-leaving')).toHaveLength(1);
});

it('flies the tile picture to where the opened picture lands, then shows the real one', async () => {
  reducedMotion(false);
  const tile = page.querySelector<HTMLImageElement>('img')!;
  vi.spyOn(tile, 'getBoundingClientRect').mockReturnValue(box(10, 20, 100, 100));
  const rise = animation();
  vi.spyOn(HTMLElement.prototype, 'getAnimations').mockReturnValue([rise as unknown as Animation]);
  const flight = animation();
  const animate = vi.spyOn(HTMLElement.prototype, 'animate').mockReturnValue(flight as unknown as Animation);
  let wrap: HTMLElement | null = null;
  transitionView('detail-open', () => {
    const panel = document.createElement('div');
    panel.className = 'file-detail-panel-current';
    panel.innerHTML = '<div class="file-detail-media-wrap" style="--file-detail-aspect: 2 / 1"></div>';
    page.append(panel);
    wrap = panel.querySelector<HTMLElement>('.file-detail-media-wrap');
    vi.spyOn(wrap!, 'getBoundingClientRect').mockReturnValue(box(0, 0, 400, 400));
  }, '.thumb');

  expect(page.classList.contains('is-rising')).toBe(true);
  const hero = document.querySelector<HTMLImageElement>('.page-hero')!;
  expect(hero.getAttribute('src')).toBe('/a.jpg');
  expect(wrap!.dataset.landing).toBe('');
  // A 2:1 picture in a 400×400 box is 400×200, centred top to bottom.
  expect(animate).toHaveBeenCalledWith(
    [
      { left: '10px', top: '20px', width: '100px', height: '100px' },
      { left: '0px', top: '100px', width: '400px', height: '200px' }
    ],
    { duration: 300, easing: 'ease-out', fill: 'both' }
  );

  rise.end();
  expect(document.querySelector('.page-hero')).not.toBeNull();
  flight.end();
  await Promise.all([rise.finished, flight.finished]);
  await Promise.resolve();
  expect(document.querySelector('.page-hero')).toBeNull();
  expect(wrap!.dataset.landing).toBeUndefined();
  expect(page.classList.contains('is-rising')).toBe(false);
});
