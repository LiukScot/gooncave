import { expect, it } from 'vitest';

import { feedDaysOf, parentIdsOf } from './exploreGrid';

import type { ExplorePost } from '@/api';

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
