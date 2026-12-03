// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useExploreSearch } from './useExploreSearch';

import type { ExploreFeed } from '@/api';
import { TAG_SEARCH_DELAY_MS } from '@/features/library/tagInputTokens';
import { useExploreUiStore } from '@/stores/exploreUiStore';

const navigate = vi.fn();
const remember = vi.fn();
vi.mock('@tanstack/react-router', () => ({ useNavigate: () => navigate }));
vi.mock('./recentSearches', () => ({ useRememberSearch: () => remember }));
// A link is anything starting with http; opening it is the caller's business.
vi.mock('./useOpenPostLink', () => ({
  useOpenPostLink: () => (value: string) => (value.startsWith('http') ? 'opened' : 'search')
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const mount = ({ feed, onExploreRoute = true }: { feed?: ExploreFeed; onExploreRoute?: boolean } = {}) => {
  let latest!: ReturnType<typeof useExploreSearch>;
  function Probe() {
    latest = useExploreSearch({
      resumed: { tagInput: 'cat', tagQuery: 'cat' } as Parameters<typeof useExploreSearch>[0]['resumed'],
      feed,
      onExploreRoute,
      showLinkedPost: vi.fn()
    });
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  return () => latest;
};

beforeEach(() => vi.useFakeTimers());

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.useRealTimers();
  vi.clearAllMocks();
  useExploreUiStore.getState().setPendingSearch(null);
});

it('starts from the resumed search and applies typing once it settles', () => {
  const search = mount();
  expect(search().tagQuery).toBe('cat');
  act(() => search().setTagInput(' dog '));
  expect(search().tagQuery).toBe('cat');
  act(() => vi.advanceTimersByTime(TAG_SEARCH_DELAY_MS));
  expect(search().tagQuery).toBe('dog');
});

it('remembers a submitted search and applies it at once', () => {
  const search = mount();
  act(() => search().setTagInput('fox'));
  act(() => search().submitSearch());
  expect(remember).toHaveBeenCalledWith('fox');
  expect(search().tagQuery).toBe('fox');
  act(() => search().searchNow('owl'));
  expect(remember).toHaveBeenCalledWith('owl');
  expect(search().tagInput).toBe('owl');
  expect(search().tagQuery).toBe('owl');
});

it('puts the current search back in the box after opening a link', () => {
  const search = mount();
  act(() => search().searchNow('https://example.test/posts/1'));
  expect(search().tagQuery).toBe('cat');
  expect(search().tagInput).toBe('cat');
});

it('takes a search handed over from the Gallery, moving a feed to Explore', () => {
  const search = mount({ feed: 'subscribed' });
  act(() => useExploreUiStore.getState().setPendingSearch('bird'));
  expect(search().tagQuery).toBe('bird');
  expect(useExploreUiStore.getState().pendingSearch).toBeNull();
  expect(navigate).toHaveBeenCalledWith({ to: '/app/explore', replace: true, search: {} });
});

it('leaves a handed-over search waiting off the Explore route', () => {
  const search = mount({ onExploreRoute: false });
  act(() => useExploreUiStore.getState().setPendingSearch('bird'));
  expect(search().tagQuery).toBe('cat');
  expect(useExploreUiStore.getState().pendingSearch).toBe('bird');
});
