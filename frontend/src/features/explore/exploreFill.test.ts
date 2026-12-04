import { afterEach, expect, it, vi } from 'vitest';

import {
  loadFeedPage,
  mergeFillOptions,
  namedSiteErrors,
  PAGE_SIZE,
  sendReadMarksFirst,
  withSlowSite
} from './exploreFill';

import { api, type ExplorePost } from '@/api';
import { flushReadQueue } from '@/features/read-marks/readQueue';

vi.mock('@/features/read-marks/readQueue', () => ({ flushReadQueue: vi.fn(async () => true) }));

afterEach(() => vi.restoreAllMocks());

const post = (remoteId: string) => ({ siteId: 's', remoteId }) as ExplorePost;
const signal = new AbortController().signal;
const sites = new Map([
  ['fa', { name: 'FurAffinity', engine: 'furaffinity' as const }],
  ['e6', { name: 'e621', engine: 'e621' as const }]
]);

const options = (popularWindow: 'all' | 'day' = 'day') =>
  mergeFillOptions({
    sort: 'popular',
    limit: 20,
    keep: () => true,
    siteById: sites,
    tagQuery: 'cat, dog  fox',
    popularWindow,
    popularDate: '2026-12-02',
    onSlowSite: vi.fn(),
    signal
  });

it('asks one site for one page of the search on screen', async () => {
  const explorePosts = vi
    .spyOn(api, 'explorePosts')
    .mockResolvedValue({ posts: [post('1')], siteErrors: [] } as unknown as Awaited<ReturnType<typeof api.explorePosts>>);
  expect(await options().fetchPage('e6', 3, signal)).toEqual([post('1')]);
  expect(explorePosts).toHaveBeenCalledWith({
    tags: ['cat', 'dog', 'fox'],
    sort: 'popular',
    window: 'day',
    date: '2026-12-02',
    siteIds: ['e6'],
    page: 3,
    limit: 20,
    signal
  });
  await options('all').fetchPage('e6', 1, signal);
  expect(explorePosts).toHaveBeenLastCalledWith(expect.objectContaining({ window: 'all', date: undefined }));
});

it('turns a site error into a rejection that keeps its code', async () => {
  vi.spyOn(api, 'explorePosts').mockResolvedValue({
    posts: [],
    siteErrors: [{ siteId: 'e6', siteName: 'e621', error: 'down', code: 'SITE_OFFLINE' }]
  } as unknown as Awaited<ReturnType<typeof api.explorePosts>>);
  await expect(options().fetchPage('e6', 1, signal)).rejects.toMatchObject({ message: 'down', code: 'SITE_OFFLINE' });
});

it('lets FurAffinity keep its own page size', () => {
  const fill = options();
  expect(fill.ownPageSize?.('fa')).toBe(true);
  expect(fill.ownPageSize?.('e6')).toBe(false);
});

it('reads a History page, keeping only the posts the filter keeps', async () => {
  const readHistory = vi
    .spyOn(api, 'readHistory')
    .mockResolvedValue({ posts: [post('1'), post('2')], nextCursor: null } as unknown as Awaited<ReturnType<typeof api.readHistory>>);
  const page = await loadFeedPage({
    sort: 'history',
    cursor: 'c1',
    siteIds: ['e6'],
    historyTags: 'cat',
    historyPeriod: 'all',
    unread: true,
    keep: (p) => p.remoteId === '2',
    signal
  });
  expect(page).toEqual({ posts: [post('2')], nextCursor: null, hasMore: false, siteErrors: [], newestAt: null });
  expect(readHistory).toHaveBeenCalledWith({
    siteIds: ['e6'],
    cursor: 'c1',
    limit: PAGE_SIZE,
    tags: 'cat',
    since: null,
    signal
  });
});

it('asks Subscriptions for unread posts after the cursor', async () => {
  const exploreSubscriptions = vi
    .spyOn(api, 'exploreSubscriptions')
    .mockResolvedValue({ posts: [], nextCursor: null, siteErrors: [] } as unknown as Awaited<ReturnType<typeof api.exploreSubscriptions>>);
  await loadFeedPage({
    sort: 'subscribed',
    cursor: 'c2',
    siteIds: ['e6'],
    historyTags: '',
    historyPeriod: 'all',
    unread: true,
    keep: () => true,
    signal
  });
  expect(exploreSubscriptions).toHaveBeenCalledWith(
    expect.objectContaining({ siteIds: ['e6'], cursor: 'c2', limit: PAGE_SIZE, unread: true })
  );
});

it('names failed and slow sites, by id when the site is unknown', () => {
  expect(namedSiteErrors([{ siteId: 'fa', error: 'down', code: 'x' }, { siteId: 'gone', error: 'e' }], sites)).toEqual([
    { siteId: 'fa', siteName: 'FurAffinity', error: 'down', code: 'x' },
    { siteId: 'gone', siteName: 'gone', error: 'e', code: undefined }
  ]);
  const skip = vi.fn();
  const slow = withSlowSite([], 'e6', skip, sites);
  expect(slow).toEqual([{ siteId: 'e6', siteName: 'e621', skip }]);
  expect(withSlowSite(withSlowSite(slow, 'x', skip, sites), 'e6', null, sites)).toEqual([
    { siteId: 'x', siteName: 'x', skip }
  ]);
});

it('sends the read marks a search filters on before it starts', async () => {
  const flush = vi.mocked(flushReadQueue);
  flush.mockClear();
  expect(await sendReadMarksFirst('new', false, signal)).toBe(true);
  expect(flush).not.toHaveBeenCalled();

  expect(await sendReadMarksFirst('history', true, signal)).toBe(true);
  expect(flush.mock.calls).toEqual([[], ['post']]);

  flush.mockClear();
  const aborted = new AbortController();
  flush.mockImplementationOnce(async () => {
    aborted.abort();
    return true;
  });
  expect(await sendReadMarksFirst('history', true, aborted.signal)).toBe(false);
  expect(flush).toHaveBeenCalledOnce();
});
