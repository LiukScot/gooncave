// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useGalleryEdgeSwipeBack } from './useGalleryEdgeSwipeBack';

import type { FileItem } from '@/api';
import type { SwipeAway } from '@/lib/edgeSwipeBack';
import { useExploreUiStore } from '@/stores/exploreUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const router = vi.hoisted(() => ({ navigate: vi.fn(), back: vi.fn() }));
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => router.navigate,
  useRouter: () => ({ history: { back: router.back } })
}));
type Swipe = { decide: () => boolean | SwipeAway; cancelled?: () => void };
const swipes = vi.hoisted(() => [] as Swipe[]);
vi.mock('@/lib/edgeSwipeBack', () => ({
  useEdgeSwipeBack: (decide: Swipe['decide'], cancelled?: () => void) => {
    swipes.push({ decide, cancelled });
  }
}));

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  swipes.length = 0;
  vi.clearAllMocks();
});

const file = { id: 'file-1' } as FileItem;
const closeDetail = vi.fn();

/** The two swipes of the last render: over a Gallery file, then over a pool page. */
const render = (pathname: string, { open = true, fullscreen = false, pushed = false } = {}) => {
  const entryPushedRef = { current: pushed };
  function Probe() {
    useGalleryEdgeSwipeBack({
      pathname,
      fullscreen,
      selectedFileRef: { current: open ? file : null },
      entryPushedRef,
      closeDetail
    });
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  const [detail, pool] = swipes.slice(-2);
  return { detail, pool, entryPushedRef };
};

it('takes a Gallery file back to the grid, and puts it back when the swipe returns', () => {
  const { detail } = render('/app/gallery');
  const away = detail.decide() as SwipeAway;
  away.leave();
  expect(closeDetail).toHaveBeenCalledOnce();
  away.stay();
  expect(router.navigate).toHaveBeenCalledWith({
    to: '/app/gallery',
    replace: true,
    search: { fileId: 'file-1', fs: undefined }
  });
});

it('leaves a file opened with its own history entry to the browser, and pushes it again forward', () => {
  const { detail, entryPushedRef } = render('/app/gallery', { pushed: true });
  expect(detail.decide()).toBe(true);
  entryPushedRef.current = false;
  detail.cancelled?.();
  expect(entryPushedRef.current).toBe(true);
});

it.each([
  ['no file is open', '/app/gallery', { open: false }],
  ['the file is fullscreen', '/app/gallery', { fullscreen: true }],
  ['the page is not the Gallery', '/app/explore', {}]
])('does not take the swipe when %s', (_, pathname, options) => {
  expect(render(pathname, options).detail.decide()).toBe(false);
});

it('takes a pool page back to the grid it was opened from', () => {
  useExploreUiStore.getState().setPoolOrigin('gallery');
  const { pool } = render('/app/pool');
  const away = pool.decide() as SwipeAway;
  away.leave();
  expect(router.navigate).toHaveBeenCalledWith({
    to: '/app/gallery',
    search: { fileId: undefined, fs: undefined }
  });
  away.stay();
  expect(router.back).toHaveBeenCalledOnce();
  expect(render('/app/gallery').pool.decide()).toBe(false);
});
