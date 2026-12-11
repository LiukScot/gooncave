// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { PoolNavigators } from './PoolNavigators';

import type { PoolNavigator } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, onClick }: React.ComponentProps<'a'>) => (
    <a onClick={onClick}>{children}</a>
  ),
  useLocation: ({ select }: { select: (s: { pathname: string; search: object }) => unknown }) =>
    select({ pathname, search })
}));

const openNearby = vi.fn(async () => undefined);
const explorePost = vi.fn();
let pathname = '/app/explore';
let search: { feed?: string } = {};

vi.mock('@/features/explore/useOpenBooruPost', () => ({
  useOpenNearbyPost: () => openNearby
}));

vi.mock('@/api', () => ({
  api: { explorePost: (...args: unknown[]) => explorePost(...args) }
}));

const pool: PoolNavigator = {
  siteId: 'site',
  siteName: 'Site',
  poolId: 'pool',
  name: 'Pool',
  position: 2,
  postCount: 3,
  prevId: '1',
  nextId: '3'
};

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  useExploreUiStore.setState({
    excursionNav: null,
    poolOrigin: null,
    openLibraryAside: null
  });
  pathname = '/app/explore';
  search = {};
  vi.clearAllMocks();
});

describe('PoolNavigators', () => {
  it('keeps Gallery as the pool origin during a Gallery excursion', () => {
    useExploreUiStore.setState({
      excursionNav: {
        backLabel: 'Back to library',
        hasPrev: false,
        hasNext: false,
        goRelative: vi.fn(),
        close: vi.fn()
      }
    });
    const container = document.createElement('div');
    root = createRoot(container);
    act(() => root?.render(<PoolNavigators pools={[pool]} />));

    act(() => container.querySelector('a')?.click());

    expect(useExploreUiStore.getState().poolOrigin).toBe('gallery');
  });

  it('remembers the Subscribed feed, not plain Explore, as the pool origin', () => {
    search = { feed: 'subscribed' };
    const container = document.createElement('div');
    root = createRoot(container);
    act(() => root?.render(<PoolNavigators pools={[pool]} />));

    act(() => container.querySelector('a')?.click());

    expect(useExploreUiStore.getState().poolOrigin).toBe('subscribed');
  });

  const clickNext = async (container: HTMLElement) => {
    await act(async () => {
      container
        .querySelector<HTMLButtonElement>('[aria-label^="Next page"]')
        ?.click();
    });
  };

  it('opens the next page through the nearby-post rule', async () => {
    const page = { remoteId: '3', libraryFileId: 'f3' };
    explorePost.mockResolvedValue({ post: page });
    const container = document.createElement('div');
    root = createRoot(container);
    act(() => root?.render(<PoolNavigators pools={[pool]} />));

    await clickNext(container);

    expect(explorePost).toHaveBeenCalledWith('site', '3');
    expect(openNearby).toHaveBeenCalledWith(page);
  });
});
