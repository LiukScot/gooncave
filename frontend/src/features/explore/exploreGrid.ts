import { groupFeedByDay } from './subscriptionFeed';

import type { ExplorePost, ExploreSort } from '@/api';
import { distributeIntoColumns } from '@/features/library/masonry';

/**
 * The ids other posts on screen name as their parent. Gelbooru-style APIs send a post's parent
 * and never say whether a post has children, so a parent looks like a lone post. Siblings are
 * uploaded together and land on the same page, so a post another one on screen calls its parent
 * is one: no request, and never a guess.
 */
export const parentIdsOf = (posts: readonly ExplorePost[]): Set<string> =>
  new Set(posts.map((post) => post.parentId).filter((id): id is string => Boolean(id)));

/**
 * The grid's days, each split into masonry columns. Subscriptions read like a photo timeline,
 * one grid per day under its date; every other feed is one undated grid.
 */
export const feedDaysOf = (
  stacks: readonly (readonly ExplorePost[])[],
  sort: ExploreSort,
  columnCount: number,
  now?: Date
) => {
  const heads = stacks.map((stack) => stack[0]);
  const days = sort === 'subscribed'
    ? groupFeedByDay(heads, now)
    : [{ key: null, monthLabel: null, dayLabel: null, posts: heads }];
  return days.map((day) => ({
    ...day,
    columns: distributeIntoColumns(day.posts, columnCount, (post) =>
      post.previewUrl && post.width && post.height ? post.width / post.height : null
    )
  }));
};
