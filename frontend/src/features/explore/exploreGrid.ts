import { Compass, History, Rss } from 'lucide-react';

import { groupFeedByDay } from './subscriptionFeed';


import { LIBRARY_SITE_ID, type ExplorePost, type ExploreSort, type ExploreWindow } from '@/api';
import { gallerySourceIconForSite } from '@/features/library/gallerySourceIcons';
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

/** The page's title and icon for the feed on screen. */
export const feedTitle = (sort: ExploreSort) =>
  sort === 'subscribed'
    ? (['Subscriptions', Rss] as const)
    : sort === 'history'
      ? (['History', History] as const)
      : (['Explore', Compass] as const);

const postCount = (count: number, more: boolean) =>
  `${new Intl.NumberFormat().format(count)}${more ? '+' : ''} ${count === 1 && !more ? 'post' : 'posts'}`;

/**
 * The count beside the page title. Explore: the posts the search finds, summed over its sites
 * (`totals`, null until they answer); a site that gives no total counts its loaded posts and adds
 * `+` while more can load. History: the posts loaded so far. Subscriptions: none, since its feed
 * only grows as it is read. Undefined when there is nothing to say.
 */
export const resultCount = ({
  sort,
  posts,
  hasMore,
  totals
}: {
  sort: ExploreSort;
  posts: readonly Pick<ExplorePost, 'siteId'>[];
  hasMore: boolean;
  totals: Readonly<Record<string, number | null>> | null;
}): string | undefined => {
  if (sort === 'subscribed') return undefined;
  if (sort === 'history') return posts.length === 0 ? undefined : postCount(posts.length, hasMore);
  if (!totals) return undefined;
  const sites = Object.entries(totals);
  const known = sites.filter((entry): entry is [string, number] => entry[1] !== null);
  if (!known.length) return posts.length === 0 ? undefined : postCount(posts.length, hasMore);
  const unknown = new Set(sites.filter(([, total]) => total === null).map(([siteId]) => siteId));
  const count =
    known.reduce((sum, [, total]) => sum + total, 0) +
    posts.filter((post) => unknown.has(post.siteId)).length;
  return postCount(count, unknown.size > 0 && hasMore);
};

/**
 * The icon of where a post comes from: the library for a Gallery file, otherwise its site, or
 * what the post says of a site no longer configured.
 */
export const postSourceIcon = (
  post: ExplorePost,
  site: Parameters<typeof gallerySourceIconForSite>[0] | undefined
) =>
  post.siteId === LIBRARY_SITE_ID
    ? { key: 'local', label: post.siteName, iconUrl: null }
    : gallerySourceIconForSite(
        site ?? { id: post.siteId, name: post.siteName, presetKey: post.engine, baseUrl: post.sourceUrl }
      );

/**
 * The period to say may hold more than the search found, when a tag search of Popular over a day,
 * week, month or year has run out; otherwise null.
 */
export const periodNoteWindow = (feed: {
  sort: ExploreSort;
  popularWindow: ExploreWindow;
  tagQuery: string;
  hasMore: boolean;
  loading: boolean;
  sitesLoading: boolean;
}): Exclude<ExploreWindow, 'all'> | null =>
  feed.sort === 'popular' &&
  feed.popularWindow !== 'all' &&
  feed.tagQuery.trim() !== '' &&
  !feed.hasMore &&
  !feed.loading &&
  !feed.sitesLoading
    ? feed.popularWindow
    : null;
