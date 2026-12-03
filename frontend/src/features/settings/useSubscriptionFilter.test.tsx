// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it } from 'vitest';

import { filterSubscriptions, useSubscriptionFilter } from './useSubscriptionFilter';

import type { BooruSite, PoolSubscription } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const sites = [{ id: 'e621' }, { id: 'dan' }] as BooruSite[];
const followed = {
  tags: ['fox', 'wolf', 'artist_a'],
  artists: ['artist_b'],
  artistSearches: new Set(['artist_a']),
  pools: [{ name: 'Fox tales', siteId: 'dan' }] as PoolSubscription[],
  siteHits: { fox: ['e621'], wolf: ['dan'], artist_a: ['e621'] },
  sites
};

it('keeps every entry with no filter, splitting artist searches from searches', () => {
  expect(filterSubscriptions(followed, '', new Set())).toEqual({
    tags: ['fox', 'wolf'],
    artistSearches: ['artist_a'],
    artists: ['artist_b'],
    pools: followed.pools
  });
});

it('keeps the entries that match the text, whatever its case and spaces', () => {
  const shown = filterSubscriptions(followed, '  FOX ', new Set());
  expect(shown.tags).toEqual(['fox']);
  expect(shown.pools).toEqual(followed.pools);
  expect(shown.artists).toEqual([]);
});

it('hides the entries found only on hidden sites, and those found nowhere', () => {
  const shown = filterSubscriptions(followed, '', new Set(['dan']));
  expect(shown).toEqual({ tags: ['fox'], artistSearches: ['artist_a'], artists: [], pools: [] });
});

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it('offers a chip that clears each filter in use', () => {
  let filter!: ReturnType<typeof useSubscriptionFilter>;
  function Probe() {
    filter = useSubscriptionFilter(followed);
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  expect(filter.chips).toEqual([]);

  act(() => {
    filter.setText(' wolf ');
    filter.toggleSite('e621');
  });
  expect(filter.chips.map((chip) => chip.label)).toEqual(['“wolf”', '1 of 2 sites']);
  expect(filter.shown.tags).toEqual(['wolf']);

  act(() => filter.toggleSite('e621'));
  expect(filter.shownSites).toBe(2);
  act(() => filter.toggleSite('dan'));
  act(() => filter.chips.forEach((chip) => chip.clear?.()));
  expect(filter.chips).toEqual([]);
  expect(filter.hiddenSites.size).toBe(0);
});
