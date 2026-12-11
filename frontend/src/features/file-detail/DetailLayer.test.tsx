// @vitest-environment happy-dom

import { act, type ComponentProps } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { DetailFrame, DetailLayer, EmptyLayer, FileInfoSection, OpenItemSections } from './DetailLayer';

import { useAppearanceStore } from '@/stores/appearanceStore';

vi.mock('@/features/pools/PoolNavigators', () => ({
  PoolNavigators: () => <div data-part="pools" />
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const render = (node: React.ReactNode) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(node));
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  useAppearanceStore.setState({ hiddenSections: [] });
});

const onWrapPointer = vi.fn();
const gestures = {
  zoom: { wrapRef: { current: null }, zoomed: false, transform: undefined, handlers: { onPointerDown: onWrapPointer } },
  mediaShape: { aspect: null, handlers: {} },
  doubleTap: {}
} as unknown as ComponentProps<typeof DetailLayer>['gestures'];

const layer = (overrides: Partial<ComponentProps<typeof DetailLayer>> = {}) => (
  <DetailLayer
    media={{ isVideo: false, width: 4, height: 3, poster: null }}
    direction={null}
    fullscreen={false}
    gestures={gestures}
    arrows={<i data-part="arrows" />}
    picture={<i data-part="picture" />}
    back={<i data-part="back" />}
    actions={<i data-part="actions" />}
    actionsInFullscreen={false}
    fullscreenToggle={<i data-part="toggle" />}
    {...overrides}
  >
    <i data-part="body" />
  </DetailLayer>
);

// The actions are portalled to the page body (PhoneActions), so they are checked on their own.
const parts = () =>
  [...document.querySelectorAll('.file-detail-panel [data-part]')].map((part) => part.getAttribute('data-part'));
const actionsShown = () => document.querySelector('.phone-actions [data-part="actions"]') !== null;

it('gives the open item every control and its sections', () => {
  render(layer());
  expect(parts()).toEqual(['arrows', 'picture', 'back', 'toggle', 'body']);
  expect(actionsShown()).toBe(true);
  expect(document.querySelector('.file-detail-panel-current')?.hasAttribute('inert')).toBe(false);
});

it('leaves a neighbour without arrows, actions or gestures', () => {
  render(layer({ direction: 'next' }));
  expect(parts()).toEqual(['picture', 'back', 'toggle', 'body']);
  expect(actionsShown()).toBe(false);
  const panel = document.querySelector('.file-detail-panel-next');
  expect(panel?.hasAttribute('inert')).toBe(true);
  expect(panel?.getAttribute('aria-hidden')).toBe('true');
  document.querySelector('.file-detail-media-wrap')?.dispatchEvent(new Event('pointerdown', { bubbles: true }));
  expect(onWrapPointer).not.toHaveBeenCalled();
});

it('keeps only the picture in fullscreen, with the actions when Appearance asks for them', () => {
  render(layer({ fullscreen: true }));
  expect(parts()).toEqual(['picture', 'body']);
  expect(actionsShown()).toBe(false);
  act(() => root?.render(layer({ fullscreen: true, actionsInFullscreen: true })));
  expect(actionsShown()).toBe(true);
});

it('holds the place of a missing neighbour', () => {
  render(<EmptyLayer direction="prev" />);
  const slot = document.querySelector('.file-detail-panel-prev');
  expect(slot?.getAttribute('aria-hidden')).toBe('true');
  expect(slot?.childElementCount).toBe(0);
});

it('titles the info section and shows its rows', () => {
  render(<FileInfoSection><span>Size: 3 MB</span></FileInfoSection>);
  expect(document.body.textContent).toBe('File infoSize: 3 MB');
});

const sections = (relatedExpected: boolean) => (
  <OpenItemSections
    pools={[]}
    related={{ posts: [], loading: true }}
    relatedExpected={relatedExpected}
    savedOpenInLibrary
    onOpenRelated={vi.fn()}
    texts={{ sources: [], failed: false, retrying: false, onRetry: vi.fn() }}
  />
);

it('shows the open item sections Appearance keeps', () => {
  render(sections(true));
  expect(document.querySelector('[data-part="pools"]')).not.toBeNull();
  expect(document.querySelector('[data-test-id="related-posts"]')).not.toBeNull();
  act(() => useAppearanceStore.setState({ hiddenSections: ['pools', 'related', 'description'] }));
  expect(document.querySelector('[data-part="pools"]')).toBeNull();
  expect(document.querySelector('[data-test-id="related-posts"]')).toBeNull();
});

const overlay = (over: Partial<ComponentProps<typeof DetailFrame>['overlay']> = {}) =>
  ({ active: false, dismissed: false, ...over }) as ComponentProps<typeof DetailFrame>['overlay'];

it('marks the frame with what it is showing and slides the three panels together', () => {
  const onTouchEnd = vi.fn();
  render(
    <DetailFrame
      overlay={overlay({ active: true })}
      swipe={{ frameRef: { current: null }, offset: -40, transitioning: true, onTouchStart: () => {}, onTouchEnd }}
      fullscreen
      video
      layers={[<i key="p" data-l="prev" />, <i key="o" data-l="open" />, <i key="n" data-l="next" />]}
    >
      <b data-part="outside" />
    </DetailFrame>
  );
  const frame = document.querySelector('.file-detail-frame')!;
  expect([...frame.classList]).toEqual([
    'file-detail-frame', 'is-overlay-active', 'is-fullscreen', 'is-video', 'is-swiping'
  ]);
  const track = frame.querySelector<HTMLElement>('.file-detail-track')!;
  expect(track.classList.contains('is-transitioning')).toBe(true);
  expect(track.style.transform).toContain('-40px');
  expect([...track.children].map((child) => child.getAttribute('data-l'))).toEqual(['prev', 'open', 'next']);
  expect(frame.querySelector(':scope > [data-part="outside"]')).not.toBeNull();
  act(() => { frame.dispatchEvent(new Event('touchcancel', { bubbles: true })); });
  expect(onTouchEnd).toHaveBeenCalledTimes(1);
});

it('is a plain frame while nothing is sliding', () => {
  render(
    <DetailFrame
      overlay={overlay({ dismissed: true })}
      swipe={{ frameRef: { current: null }, offset: 0, transitioning: false, onTouchStart: () => {}, onTouchEnd: () => {} }}
      fullscreen={false}
      video={false}
      layers={[null, <i key="o" />, null]}
    />
  );
  const frame = document.querySelector('.file-detail-frame')!;
  expect(frame.className).toBe('file-detail-frame is-overlay-dismissed');
  expect(frame.querySelector('.file-detail-track')!.className).toBe('file-detail-track');
});
