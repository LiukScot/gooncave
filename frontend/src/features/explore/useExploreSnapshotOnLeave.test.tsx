// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { readExploreQuery, readExploreSnapshot, writeExploreSnapshot } from './exploreSnapshot';
import { useExploreSnapshotOnLeave } from './useExploreSnapshotOnLeave';

import type { ExplorePost } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

afterEach(() => writeExploreSnapshot(null));

const query = {
  tagInput: 'cat',
  tagQuery: 'cat',
  sort: 'new' as const,
  popularWindow: 'day' as const,
  popularDate: '2026-12-02',
  disabledSiteIds: []
};
const progress = { streams: new Map(), subscriptionCursor: 'next', seen: { keys: new Set(['s:1']) } };

function View({ posts, leave }: { posts: ExplorePost[]; leave: () => typeof progress }) {
  useExploreSnapshotOnLeave(
    { searchKey: 'key', isHistory: false, query, posts, siteErrors: [], hasMore: true, subscriptionNewestAt: 5 },
    leave
  );
  return null;
}

const mountAndLeave = (first: ExplorePost[], last: ExplorePost[], leave: () => typeof progress) => {
  const root = createRoot(document.createElement('div'));
  act(() => root.render(<View posts={first} leave={leave} />));
  act(() => root.render(<View posts={last} leave={leave} />));
  act(() => root.unmount());
};

it('keeps the latest results and where the search had got to', () => {
  const leave = vi.fn(() => progress);
  const post = { siteId: 's', remoteId: '1' } as ExplorePost;
  mountAndLeave([], [post], leave);

  expect(leave).toHaveBeenCalledOnce();
  expect(readExploreQuery()).toEqual(query);
  expect(readExploreSnapshot('key')).toMatchObject({
    posts: [post],
    hasMore: true,
    subscriptionCursor: 'next',
    subscriptionNewestAt: 5,
    seen: progress.seen
  });
});

it('keeps only the query of a search with nothing to show', () => {
  mountAndLeave([], [], () => progress);
  expect(readExploreQuery()).toEqual(query);
  expect(readExploreSnapshot('key')).toBeNull();
});
