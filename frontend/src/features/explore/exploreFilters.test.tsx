// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useDisabledSites } from './useDisabledSites';
import { useHistoryFilter } from './useHistoryFilter';
import { useUnreadFilter } from './useUnreadFilter';

import type { ExplorePost, ExploreSort } from '@/api';
import { TAG_SEARCH_DELAY_MS } from '@/features/library/tagInputTokens';
import * as readQueue from '@/features/read-marks/readQueue';
import { readUnreadOnly } from '@/features/read-marks/unreadOnly';

vi.mock('@/features/read-marks/readQueue', () => ({
  queueRead: vi.fn(),
  rememberReadPosts: vi.fn()
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

/** Renders `use` in a probe and returns a getter for its latest result. */
function mount<T>(use: () => T): () => T {
  let latest: T;
  function Probe() {
    latest = use();
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  return () => latest;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.useRealTimers();
  vi.clearAllMocks();
  localStorage.clear();
});

it('applies the History tag box once typing settles, lower-cased and trimmed', () => {
  const history = mount(useHistoryFilter);
  act(() => history().setHistoryTagInput('  Blue_Sky '));
  expect(history().historyTags).toBe('');
  act(() => vi.advanceTimersByTime(TAG_SEARCH_DELAY_MS));
  expect(history().historyTags).toBe('blue_sky');
});

it('applies a History search at once when asked', () => {
  const history = mount(useHistoryFilter);
  act(() => history().searchHistoryNow('Cat'));
  expect(history().historyTagInput).toBe('Cat');
  expect(history().historyTags).toBe('cat');
});

it('switches a site off and on, and all of them back on', () => {
  const sites = mount(() => useDisabledSites(['a']));
  act(() => sites().toggleSite('b'));
  expect([...sites().disabledSiteIds]).toEqual(['a', 'b']);
  act(() => sites().toggleSite('a'));
  expect([...sites().disabledSiteIds]).toEqual(['b']);
  act(() => sites().enableAllSites());
  expect(sites().disabledSiteIds.size).toBe(0);
});

const post = { siteId: 's', remoteId: '1' } as ExplorePost;

it('remembers the Unread only switch, and keeps it off on History', () => {
  let sort: ExploreSort = 'new';
  const unread = mount(() =>
    useUnreadFilter({ readTrackingEnabled: true, sort, posts: [], selectedPost: null })
  );
  act(() => unread().toggleUnreadOnly());
  expect(unread().unreadOnly).toBe(true);
  expect(readUnreadOnly('explore')).toBe(true);
  sort = 'history';
  act(() => root?.render(null));
  const onHistory = mount(() =>
    useUnreadFilter({ readTrackingEnabled: true, sort, posts: [], selectedPost: null })
  );
  expect(onHistory().unreadOnly).toBe(false);
});

it('marks the open post read only while read tracking is on', () => {
  mount(() => useUnreadFilter({ readTrackingEnabled: false, sort: 'new', posts: [post], selectedPost: post }));
  expect(readQueue.queueRead).not.toHaveBeenCalled();
  act(() => root?.unmount());
  const unread = mount(() =>
    useUnreadFilter({ readTrackingEnabled: true, sort: 'new', posts: [post], selectedPost: post })
  );
  expect(readQueue.queueRead).toHaveBeenCalledWith('post', 's:1');
  expect(readQueue.rememberReadPosts).toHaveBeenCalledWith([post]);
  act(() => unread().toggleUnreadOnly());
  expect(unread().unreadOnly).toBe(true);
});

it('ignores the switch while read tracking is off', () => {
  const unread = mount(() =>
    useUnreadFilter({ readTrackingEnabled: false, sort: 'new', posts: [], selectedPost: null })
  );
  act(() => unread().toggleUnreadOnly());
  expect(unread().unreadOnly).toBe(false);
  expect(readUnreadOnly('explore')).toBe(false);
});
