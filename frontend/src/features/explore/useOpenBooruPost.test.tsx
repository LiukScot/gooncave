// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { explorePostKey } from './navSequence';
import { useOpenBooruPost, useOpenPoolPage, useOpenPostOverGallery } from './useOpenBooruPost';

import type { LibraryAwarePost } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

const router = vi.hoisted(() => ({
  navigate: vi.fn(),
  back: vi.fn(),
  pathname: '/app/explore'
}));
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => router.navigate,
  useLocation: ({ select }: { select: (state: { pathname: string }) => string }) => select({ pathname: router.pathname }),
  useRouter: () => ({ history: { back: router.back } })
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const renderHook = async <T,>(hook: () => T) => {
  const result = { current: undefined as T };
  function Probe() {
    result.current = hook();
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  return result;
};

const post = (remoteId: string) => ({ siteId: 'site', remoteId }) as LibraryAwarePost;
/** The `search` the last navigation asked for, worked out from the search before it. */
const lastNavigation = (previous: { feed?: string } = {}) => {
  const options = router.navigate.mock.calls.at(-1)?.[0] as {
    to: string;
    replace?: boolean;
    search: object | ((previous: object) => object);
  };
  const search = typeof options.search === 'function' ? options.search(previous) : options.search;
  return { to: options.to, replace: options.replace, search };
};
const bridge = {
  backLabel: 'Back to library',
  hasPrev: true,
  hasNext: false,
  goRelative: () => undefined,
  close: () => undefined
};

beforeEach(() => {
  router.navigate.mockReset();
  router.back.mockReset();
  router.pathname = '/app/explore';
  useExploreUiStore.setState({ pendingPost: null, excursionNav: null, galleryBridge: null, poolContext: null });
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
});

describe('useOpenBooruPost', () => {
  it('shows the post aside, in place of the current entry, keeping the feed', async () => {
    const excursion = { ...bridge, backLabel: 'Back to pool' };
    useExploreUiStore.setState({ excursionNav: excursion });
    const open = await renderHook(useOpenBooruPost);
    open.current(post('1'));
    expect(useExploreUiStore.getState().pendingPost).toEqual({ post: post('1'), anchors: false });
    // An excursion already running keeps its way back.
    expect(useExploreUiStore.getState().excursionNav).toBe(excursion);
    expect(lastNavigation({ feed: 'subscribed' })).toEqual({
      to: '/app/explore',
      replace: true,
      search: { post: explorePostKey(post('1')), feed: 'subscribed' }
    });
  });

  it('opened over the Gallery, comes back through the Gallery’s own controls', async () => {
    router.pathname = '/app/gallery';
    useExploreUiStore.setState({ galleryBridge: bridge });
    const open = await renderHook(useOpenBooruPost);
    open.current(post('1'));
    expect(useExploreUiStore.getState().excursionNav).toBe(bridge);
  });
});

describe('useOpenPoolPage', () => {
  it('makes the pool the sequence and the page the reader’s place', async () => {
    useExploreUiStore.setState({ excursionNav: bridge });
    const open = await renderHook(useOpenPoolPage);
    const pages = [post('1'), post('2')];
    open.current({ siteId: 'site', poolId: '7', postIds: ['1', '2'] }, pages, pages[1]);
    expect(useExploreUiStore.getState()).toMatchObject({
      poolContext: { siteId: 'site', poolId: '7', postIds: ['1', '2'], posts: pages },
      pendingPost: { post: pages[1], anchors: true },
      excursionNav: null
    });
    expect(lastNavigation()).toMatchObject({ to: '/app/explore', replace: false });
  });
});

describe('useOpenPostOverGallery', () => {
  it('pushes the post over the Gallery, and Back returns to it by history', async () => {
    const open = await renderHook(useOpenPostOverGallery);
    open.current(post('1'));
    const excursion = useExploreUiStore.getState().excursionNav;
    expect(excursion).toMatchObject({ backLabel: 'Back to library', hasPrev: false, hasNext: false, returnsByBack: true });
    expect(lastNavigation()).toEqual({ to: '/app/explore', replace: undefined, search: { post: explorePostKey(post('1')) } });
    excursion?.close();
    expect(router.back).toHaveBeenCalledOnce();
  });
});
