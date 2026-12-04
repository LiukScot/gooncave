// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useExploreEdgeSwipeBack } from './useExploreEdgeSwipeBack';

import type { ExplorePost } from '@/api';
import type { SwipeAway } from '@/lib/edgeSwipeBack';
import type { GalleryExcursionNav } from '@/stores/exploreUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const router = vi.hoisted(() => ({ navigate: vi.fn(), back: vi.fn() }));
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => router.navigate,
  useRouter: () => ({ history: { back: router.back } })
}));
const swipe = vi.hoisted(() => ({
  decide: null as null | (() => boolean | SwipeAway),
  cancelled: null as null | (() => void)
}));
vi.mock('@/lib/edgeSwipeBack', () => ({
  useEdgeSwipeBack: (decide: () => boolean | SwipeAway, cancelled: () => void) => {
    swipe.decide = decide;
    swipe.cancelled = cancelled;
  }
}));

const post = (remoteId: string): ExplorePost => ({
  remoteId,
  previewUrl: null,
  sampleUrl: null,
  fileUrl: null,
  width: null,
  height: null,
  score: 10,
  rating: null,
  md5: null,
  createdAt: null,
  tags: [],
  favCount: null,
  uploader: null,
  fileExt: null,
  fileSize: null,
  favorited: false,
  voted: null,
  siteId: 'site',
  siteName: 'Site',
  engine: 'danbooru',
  sourceUrl: `https://example.test/posts/${remoteId}`,
  parentId: null,
  hasChildren: false,
  poolIds: []
});

const open = post('open');
const anchor = post('anchor');
const excursion = (returnsByBack: boolean): GalleryExcursionNav => ({
  backLabel: 'Back to library',
  hasPrev: false,
  hasNext: false,
  goRelative: () => {},
  close: () => {},
  returnsByBack
});

let root: ReturnType<typeof createRoot> | null = null;
const calls = {
  setSelectedPost: vi.fn(),
  setPoolContext: vi.fn(),
  setExcursionNav: vi.fn(),
  setPendingPost: vi.fn(),
  leave: vi.fn()
};

const render = async (
  overrides: Partial<Parameters<typeof useExploreEdgeSwipeBack>[0]> = {}
) => {
  const entryPushedRef = { current: false };
  let swiped: { current: ExplorePost | null } = { current: null };
  function Probe() {
    swiped = useExploreEdgeSwipeBack({
      enabled: true,
      feed: 'subscribed',
      selectedPost: open,
      poolContext: null,
      excursionNav: null,
      anchorKey: null,
      entryPushedRef,
      ...calls,
      ...overrides
    });
    return null;
  }
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe />));
  return { entryPushedRef, swiped: () => swiped.current, decide: () => swipe.decide!() };
};

beforeEach(() => {
  router.navigate.mockReset();
  router.back.mockReset();
  for (const call of Object.values(calls)) call.mockReset();
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

describe('useExploreEdgeSwipeBack', () => {
  it('leaves the swipe to others with no post open, while off, or over fullscreen', async () => {
    expect((await render({ selectedPost: null })).decide()).toBe(false);
    expect((await render({ enabled: false })).decide()).toBe(false);
    const fullscreen = document.createElement('div');
    fullscreen.className = 'file-detail-media-wrap is-fullscreen';
    document.body.append(fullscreen);
    expect((await render()).decide()).toBe(false);
  });

  it('steps back in history when opening the post pushed an entry', async () => {
    const { entryPushedRef, decide } = await render();
    entryPushedRef.current = true;
    expect(decide()).toBe(true);
  });

  it('closes a post opened from its link and opens it again when the swipe returns', async () => {
    const away = (await render()).decide() as SwipeAway;
    away.leave();
    expect(calls.leave).toHaveBeenCalledOnce();
    away.stay();
    expect(calls.setSelectedPost).toHaveBeenCalledWith(open);
  });

  it('goes back by history to an excursion that came from the entry before', async () => {
    expect((await render({ excursionNav: excursion(true) })).decide()).toBe(true);
  });

  it('puts an excursion back in this entry when the swipe returns', async () => {
    const nav = excursion(false);
    const away = (await render({ excursionNav: nav })).decide() as SwipeAway;
    away.stay();
    expect(calls.setExcursionNav).toHaveBeenCalledWith(nav);
    expect(calls.setPendingPost).toHaveBeenCalledWith({ post: open, anchors: false, place: undefined });
    expect(router.navigate).toHaveBeenCalledWith({
      to: '/app/explore',
      replace: true,
      search: { post: 'site:open', feed: 'subscribed' }
    });
    expect(router.back).not.toHaveBeenCalled();
  });

  it('puts the pool and the reader’s place back, returning to the pool’s entry', async () => {
    const pool = { siteId: 'site', poolId: '1', postIds: ['anchor', 'open'], posts: [anchor, open] };
    const away = (await render({ poolContext: pool, anchorKey: 'site:anchor' })).decide() as SwipeAway;
    away.stay();
    expect(calls.setPoolContext).toHaveBeenCalledWith(pool);
    expect(calls.setPendingPost).toHaveBeenCalledWith({ post: open, anchors: false, place: anchor });
    expect(router.back).toHaveBeenCalledOnce();
    expect(router.navigate).not.toHaveBeenCalled();
  });

  it('remembers the swiped post, and a swipe back forward restores the pushed entry', async () => {
    const { entryPushedRef, swiped, decide } = await render();
    decide();
    expect(swiped()).toBe(open);
    swipe.cancelled!();
    expect(entryPushedRef.current).toBe(true);
  });
});
