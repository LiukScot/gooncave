// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useExploreHiddenTags } from './useExploreHiddenTags';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const settings = vi.hoisted(() => ({
  current: { tags: ['gore', 'scat'], applyToExplore: true, applyToSubscriptions: false, loaded: true }
}));
vi.mock('@/hooks/settings', () => ({ useBlacklistSettings: () => ({ ...settings.current }) }));

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

const read = (subscriptions: boolean, tagQuery: string) => {
  const seen: ReturnType<typeof useExploreHiddenTags>[] = [];
  function Probe() {
    seen.push(useExploreHiddenTags(subscriptions, tagQuery));
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root!.render(<Probe />));
  act(() => root!.render(<Probe />));
  return seen;
};

it.each([
  { loaded: false, tags: [], empty: false },
  { loaded: true, tags: [], empty: true },
  { loaded: true, tags: ['gore'], empty: false }
])('only suggests setup for an empty, loaded blacklist %o', ({ loaded, tags, empty }) => {
  const previous = settings.current;
  settings.current = { ...previous, tags, loaded };
  try {
    expect(read(false, 'gore')[0].empty).toBe(empty);
  } finally {
    settings.current = previous;
  }
});

it('hides the blacklist from a search unless the search asks for the tag', () => {
  const [first, again] = read(false, 'gore');
  expect([...first.tags]).toEqual(['scat']);
  expect(first.loaded).toBe(true);
  // A new settings object with the same fields keeps the same set, so nothing searches again.
  expect(again.tags).toBe(first.tags);
});

it('leaves Subscriptions alone when the blacklist does not apply there', () => {
  expect([...read(true, '')[0].tags]).toEqual([]);
});
