import { describe, expect, it } from 'vitest';

import { feedDaysOf, feedTitle, parentIdsOf, periodNoteWindow, postSourceIcon, resultCount } from './exploreGrid';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';

const post = (remoteId: string, extra: Partial<ExplorePost> = {}) =>
  ({ siteId: 's', remoteId, parentId: null, previewUrl: 'p', width: 100, height: 100, createdAt: '2026-12-02T10:00:00Z', ...extra }) as ExplorePost;

it('collects the parents named by posts on screen', () => {
  expect([...parentIdsOf([post('1', { parentId: '9' }), post('2'), post('3', { parentId: '9' })])]).toEqual(['9']);
});

it('puts every feed but Subscriptions in one undated grid', () => {
  const days = feedDaysOf([[post('1')], [post('2'), post('2b')], [post('3')]], 'new', 2);
  expect(days).toHaveLength(1);
  expect(days[0].key).toBeNull();
  expect(days[0].columns.flat().map((p) => p.remoteId).sort()).toEqual(['1', '2', '3']);
  expect(days[0].columns).toHaveLength(2);
});

it('splits Subscriptions into one grid per day', () => {
  const days = feedDaysOf(
    [[post('1')], [post('2', { createdAt: '2026-11-30T10:00:00Z' })]],
    'subscribed',
    1,
    new Date('2026-12-02T12:00:00Z')
  );
  expect(days.map((day) => day.posts.map((p) => p.remoteId))).toEqual([['1'], ['2']]);
});

it('titles each feed', () => {
  expect(feedTitle('subscribed')[0]).toBe('Subscriptions');
  expect(feedTitle('history')[0]).toBe('History');
  expect(feedTitle('hot')[0]).toBe('Explore');
});

describe('resultCount', () => {
  const loaded = (siteId: string, count: number) => Array.from({ length: count }, () => ({ siteId }));
  const posts = [...loaded('gelbooru', 30), ...loaded('e621', 18)];
  const count = (totals: Record<string, number | null> | null, hasMore = true) =>
    resultCount({ sort: 'new', posts, hasMore, totals });

  it('sums what each site says the search finds, not what loaded', () => {
    expect(count({ gelbooru: 48_213, danbooru: 1_200 })).toBe(`${(49_413).toLocaleString()} posts`);
  });

  it('counts the loaded posts of a site without a total and adds + while more can load', () => {
    expect(count({ gelbooru: 50_000, e621: null })).toBe(`${(50_018).toLocaleString()}+ posts`);
    expect(count({ gelbooru: 50_000, e621: null }, false)).toBe(`${(50_018).toLocaleString()} posts`);
  });

  it('falls back to the loaded posts when no site gives a total', () => {
    expect(count({ e621: null })).toBe('48+ posts');
    expect(count({})).toBe('48+ posts');
    expect(resultCount({ sort: 'new', posts: [], hasMore: false, totals: { e621: null } })).toBeUndefined();
  });

  it('says nothing until the totals answer', () => {
    expect(count(null)).toBeUndefined();
  });

  it('counts the loaded posts when the totals could not be read', () => {
    expect(count({})).toBe('48+ posts');
  });

  it('shows no count on Subscriptions and the loaded posts on History', () => {
    expect(resultCount({ sort: 'subscribed', posts, hasMore: true, totals: { gelbooru: 9 } })).toBeUndefined();
    expect(resultCount({ sort: 'history', posts, hasMore: true, totals: null })).toBe('48+ posts');
    expect(resultCount({ sort: 'history', posts: loaded('e621', 1), hasMore: false, totals: null })).toBe('1 post');
    expect(resultCount({ sort: 'history', posts: [], hasMore: false, totals: null })).toBeUndefined();
  });
});

it('names the library for a Gallery file and the post’s site otherwise', () => {
  const local = { siteId: LIBRARY_SITE_ID, siteName: 'Library' } as ExplorePost;
  expect(postSourceIcon(local, undefined)).toEqual({ key: 'local', label: 'Library', iconUrl: null });
  const remote = { siteId: 'gone', siteName: 'e621', engine: 'e621', sourceUrl: 'https://e621.net/posts/1' } as ExplorePost;
  expect(postSourceIcon(remote, undefined).label).toBe('e621');
});

describe('periodNoteWindow', () => {
  const ranOut = {
    sort: 'popular' as const,
    popularWindow: 'week' as const,
    tagQuery: ' wolf ',
    hasMore: false,
    loading: false,
    sitesLoading: false
  };

  it('names the period once a tag search of Popular has run out', () => {
    expect(periodNoteWindow(ranOut)).toBe('week');
  });

  it.each([
    ['another feed', { sort: 'new' as const }],
    ['all time', { popularWindow: 'all' as const }],
    ['no tags', { tagQuery: '  ' }],
    ['more to load', { hasMore: true }],
    ['a page loading', { loading: true }],
    ['the sites loading', { sitesLoading: true }]
  ])('says nothing for %s', (_case, change) => {
    expect(periodNoteWindow({ ...ranOut, ...change })).toBeNull();
  });
});
