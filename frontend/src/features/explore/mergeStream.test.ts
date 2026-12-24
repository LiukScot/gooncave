import { describe, expect, it, vi } from 'vitest';

import {
  blockingSiteId,
  closeStream,
  emptyStream,
  fillPages,
  ingestPage,
  openStreams,
  pageLimitForMerge,
  rankHotCandidates,
  releaseReady,
  type FillOptions,
  type PageFetcher,
  type SiteStream
} from './mergeStream';

import type { ExplorePost } from '@/api';

const post = (
  siteId: string,
  remoteId: string,
  score: number,
  extra: Partial<ExplorePost> = {}
): ExplorePost =>
  ({
    remoteId,
    score,
    md5: null,
    createdAt: null,
    tags: [],
    siteId,
    ...extra
  }) as ExplorePost;

const ingest = (
  streams: Map<string, SiteStream>,
  siteId: string,
  page: number,
  posts: ExplorePost[],
  limit = 3
) =>
  ingestPage(streams, {
    siteId,
    page,
    posts,
    limit,
    sort: 'popular',
    keep: () => true
  });

const ids = (posts: ExplorePost[]) => posts.map((entry) => entry.remoteId);

describe('pageLimitForMerge', () => {
  it('splits New across sites instead of asking every site for a full page', () => {
    expect(pageLimitForMerge('new', 40, 4)).toBe(10);
    expect(pageLimitForMerge('new', 40, 3)).toBe(14);
  });

  it('keeps a full ranking sample for score-based sorts', () => {
    expect(pageLimitForMerge('popular', 40, 4)).toBe(40);
    expect(pageLimitForMerge('hot', 40, 4)).toBe(40);
  });

  it('asks for the largest page when read posts are hidden, since most of a page may be dropped', () => {
    expect(pageLimitForMerge('new', 40, 4, true)).toBe(100);
    expect(pageLimitForMerge('popular', 40, 4, true)).toBe(100);
    expect(pageLimitForMerge('hot', 40, 4, true)).toBe(40);
  });
});

describe('releaseReady', () => {
  it('holds back what a lower-ranked site could still outrank', () => {
    let streams = new Map<string, SiteStream>();
    streams = ingest(streams, 'a', 1, [
      post('a', 'a1', 2000),
      post('a', 'a2', 1000),
      post('a', 'a3', 500)
    ]);
    streams = ingest(streams, 'b', 1, [
      post('b', 'b1', 300),
      post('b', 'b2', 120),
      post('b', 'b3', 20)
    ]);

    // Site A stops at 500, so nothing below 500 is safe yet: B's 300 could
    // still be beaten by A's next page.
    const first = releaseReady(streams);
    expect(ids(first.posts)).toEqual(['a1', 'a2', 'a3']);

    // A's second page lands where B was waiting; now B can come through.
    const next = ingest(first.streams, 'a', 2, [
      post('a', 'a4', 499),
      post('a', 'a5', 250),
      post('a', 'a6', 100)
    ]);
    // A now stops at 100, B at 20: everything down to 100 is safe, and the
    // two sites interleave by score instead of by page.
    const second = releaseReady(next);
    expect(ids(second.posts)).toEqual(['a4', 'b1', 'a5', 'b2', 'a6']);
    expect(second.streams.get('b')!.buffer.map((entry) => entry.post.remoteId)).toEqual(['b3']);
  });

  it('releases everything once every site is exhausted', () => {
    let streams = new Map<string, SiteStream>();
    streams = ingest(streams, 'a', 1, [post('a', 'a1', 900)]);
    streams = ingest(streams, 'b', 1, [post('b', 'b1', 10)]);
    const released = releaseReady(streams);
    expect(ids(released.posts)).toEqual(['a1', 'b1']);
  });

  it('shows nothing while a site has not answered yet', () => {
    let streams = new Map<string, SiteStream>([['b', emptyStream()]]);
    streams = ingest(streams, 'a', 1, [post('a', 'a1', 900)]);
    expect(releaseReady(streams).posts).toEqual([]);
    expect(ids(releaseReady(closeStream(streams, 'b')).posts)).toEqual(
      ['a1']
    );
  });

  it('keeps the booru order for the new sort even when dates disagree', () => {
    let streams = new Map<string, SiteStream>();
    streams = ingestPage(streams, {
      siteId: 'a',
      page: 1,
      posts: [
        post('a', 'old', 0, { createdAt: '2026-01-01T00:00:00Z' }),
        post('a', 'recent', 0, { createdAt: '2026-06-01T00:00:00Z' }),
        post('a', 'undated', 0)
      ],
      limit: 3,
      sort: 'new',
      keep: () => true
    });
    const released = releaseReady(closeStream(streams, 'a'));
    expect(ids(released.posts)).toEqual(['old', 'recent', 'undated']);
  });
});

describe('ingestPage', () => {
  it('drops what keep rejects but still reads the page the booru sent', () => {
    const streams = ingestPage(new Map(), {
      siteId: 'a',
      page: 1,
      posts: [post('a', 'a1', 900), post('a', 'a2', 300)],
      limit: 2,
      sort: 'popular',
      keep: (entry) => entry.remoteId !== 'a2'
    });
    const stream = streams.get('a')!;
    expect(stream.buffer.map((entry) => entry.post.remoteId)).toEqual(['a1']);
    // The filtered post still sets where the site's ranking stopped, and a
    // full page still means there is more behind it.
    expect(stream.lastRank).toBe(300);
    expect(stream.exhausted).toBe(false);
  });

  it('goes on from the last post a site sent when it answers with its own page size', () => {
    const page = (number: number, remoteIds: string[]) => (streams: Map<string, SiteStream>) =>
      ingestPage(streams, {
        siteId: 'fa',
        page: number,
        posts: remoteIds.map((remoteId) => post('fa', remoteId, 0)),
        limit: 2,
        sort: 'new',
        keep: () => true,
        ownPageSize: true
      });
    const streams = page(2, ['f4', 'f5', 'f6'])(page(1, ['f1', 'f2', 'f3'])(new Map()));
    expect(streams.get('fa')!.buffer.map((entry) => entry.rank)).toEqual([-0, -1, -2, -3, -4, -5]);
  });

  it('marks a short page as the end of the site', () => {
    const streams = ingest(new Map(), 'a', 1, [post('a', 'a1', 900)]);
    expect(streams.get('a')!.exhausted).toBe(true);
    expect(blockingSiteId(streams)).toBeNull();
  });
});

describe('blockingSiteId', () => {
  it('picks the site whose unfetched posts could rank highest', () => {
    let streams = new Map<string, SiteStream>();
    streams = ingest(streams, 'a', 1, [
      post('a', 'a1', 900),
      post('a', 'a2', 800),
      post('a', 'a3', 500)
    ]);
    streams = ingest(streams, 'b', 1, [
      post('b', 'b1', 90),
      post('b', 'b2', 80),
      post('b', 'b3', 50)
    ]);
    expect(blockingSiteId(streams)).toBe('a');
    expect(blockingSiteId(closeStream(streams, 'a'))).toBe('b');
  });
});

/**
 * A stand-in booru: `pages` is what it answers, in order, page 1 first. The
 * calls it received are recorded so a test can assert who was asked, which
 * is the whole point of driving the merge from the blocking site.
 */
const fakeSites = (pages: Record<string, ExplorePost[][]>) => {
  const calls: string[] = [];
  const fetchPage = async (siteId: string, page: number) => {
    calls.push(`${siteId}:${page}`);
    const answer = pages[siteId]?.[page - 1];
    if (!answer) throw new Error(`${siteId} has no page ${page}`);
    return answer;
  };
  return { calls, fetchPage };
};

const options = (
  fetchPage: PageFetcher,
  overrides: Partial<FillOptions> = {}
): FillOptions => ({
  sort: 'popular',
  limit: 3,
  target: 6,
  maxRounds: 5,
  keep: () => true,
  fetchPage,
  ...overrides
});

describe('openStreams', () => {
  it('aborts the underlying site request when it times out', async () => {
    let requestSignal: AbortSignal | undefined;
    const fetchPage: PageFetcher = (_siteId, _page, signal) => {
      requestSignal = signal;
      return new Promise(() => undefined);
    };

    await openStreams(
      ['stuck'],
      options(fetchPage, { siteTimeoutMs: 5 })
    );

    expect(requestSignal?.aborted).toBe(true);
  });

  it('releases healthy sites when another site never answers', async () => {
    const fetchPage: PageFetcher = (siteId) =>
      siteId === 'stuck'
        ? new Promise(() => undefined)
        : Promise.resolve([post('healthy', 'ready', 10)]);

    const result = await openStreams(
      ['stuck', 'healthy'],
      options(fetchPage, { siteTimeoutMs: 5 })
    );

    expect(ids(result.posts)).toEqual(['ready']);
    expect(result.errors).toEqual([
      { siteId: 'stuck', error: 'Site request timed out' }
    ]);
  });

  it('offers to skip a slow site and goes on without it once skipped', async () => {
    const fetchPage: PageFetcher = (siteId) =>
      siteId === 'stuck'
        ? new Promise(() => undefined)
        : Promise.resolve([post('healthy', 'ready', 10)]);
    const reports: [string, boolean][] = [];

    const result = await openStreams(
      ['stuck', 'healthy'],
      options(fetchPage, {
        slowSiteMs: 5,
        onSlowSite: (siteId, skip) => {
          reports.push([siteId, skip !== null]);
          skip?.();
        }
      })
    );

    expect(ids(result.posts)).toEqual(['ready']);
    expect(result.errors).toEqual([{ siteId: 'stuck', error: 'Skipped' }]);
    // Offered once, then withdrawn; the site that answered was never named.
    expect(reports).toEqual([
      ['stuck', true],
      ['stuck', false]
    ]);
  });

  it('interleaves sites by score across pages, not by page', async () => {
    const { calls, fetchPage } = fakeSites({
      a: [
        [post('a', 'a1', 2000), post('a', 'a2', 1000), post('a', 'a3', 500)],
        [post('a', 'a4', 499), post('a', 'a5', 250), post('a', 'a6', 100)]
      ],
      b: [[post('b', 'b1', 300), post('b', 'b2', 120), post('b', 'b3', 20)]]
    });
    const result = await openStreams(['a', 'b'], options(fetchPage));

    // A's page 2 stops at 100, so everything down to 100 is safe: B's 300
    // lands between A's 499 and 250 instead of after A's whole first page.
    // B's 120 and A's 100 are past the six asked for and wait for the next load.
    expect(ids(result.posts)).toEqual(['a1', 'a2', 'a3', 'a4', 'b1', 'a5']);
    // Only A is asked for more: B's page 2 could not have been shown yet.
    expect(calls).toEqual(['a:1', 'b:1', 'a:2']);
    expect(result.hasMore).toBe(true);
  });

  it('keeps going when a site fails, and reports it', async () => {
    const { fetchPage } = fakeSites({
      a: [[post('a', 'a1', 900)]],
      b: []
    });
    const result = await openStreams(['a', 'b'], options(fetchPage));

    expect(ids(result.posts)).toEqual(['a1']);
    expect(result.errors).toEqual([{ siteId: 'b', error: 'b has no page 1' }]);
    // Both sites are done — the failed one must not hold the merge open.
    expect(result.hasMore).toBe(false);
  });

  it('drops what keep rejects without ending the list early', async () => {
    const { fetchPage } = fakeSites({
      a: [
        [post('a', 'a1', 900), post('a', 'a2', 800), post('a', 'a3', 700)],
        [post('a', 'a4', 600)]
      ]
    });
    const result = await openStreams(
      ['a'],
      options(fetchPage, { keep: (entry) => entry.remoteId !== 'a2' })
    );

    expect(ids(result.posts)).toEqual(['a1', 'a3', 'a4']);
  });
});

describe('fillPages', () => {
  it('stops at the round cap instead of fetching forever', async () => {
    // Two sites a point apart free one post per round: the cap is what keeps
    // a Load more from turning into an unbounded run of requests.
    const page = (siteId: string, n: number) => [
      post(siteId, `${siteId}${n}`, 1000 - n * 2)
    ];
    const { calls, fetchPage } = fakeSites({
      a: Array.from({ length: 20 }, (_, n) => page('a', n * 2)),
      b: Array.from({ length: 20 }, (_, n) => page('b', n * 2 + 1))
    });
    const opened = await openStreams(
      ['a', 'b'],
      options(fetchPage, { limit: 1, target: 100, maxRounds: 2 })
    );
    const before = calls.length;

    const more = await fillPages(
      opened.streams,
      options(fetchPage, { limit: 1, target: 100, maxRounds: 3 })
    );

    expect(calls.length - before).toBe(3);
    expect(more.hasMore).toBe(true);
  });

  it('goes on past every cap until a load has a post to show', async () => {
    // One site, one post per page, and only the twentieth post unread.
    const { calls, fetchPage } = fakeSites({
      a: Array.from({ length: 30 }, (_, n) => [post('a', `a${n}`, 1000 - n)])
    });

    const opened = await openStreams(
      ['a'],
      options(fetchPage, { limit: 1, target: 40, maxRounds: 2, minPosts: 3, keep: (entry) => entry.remoteId === 'a19' })
    );

    expect(ids(opened.posts)).toEqual(['a19']);
    expect(calls.length).toBeGreaterThan(2 * 3);
    expect(opened.hasMore).toBe(true);
  });

  it('stops a load with nothing to show once its search is replaced', async () => {
    const controller = new AbortController();
    let asked = 0;
    const opened = await openStreams(['a'], options(async (_siteId, page) => {
      asked += 1;
      if (asked === 10) controller.abort();
      return [post('a', `a${page}`, 1000 - page)];
    }, { limit: 1, target: 40, maxRounds: 2, keep: () => false, signal: controller.signal }));

    expect(opened.posts).toEqual([]);
    expect(asked).toBe(10);
  });

  it('goes past the round cap while read posts leave too few to show', async () => {
    // One site, one post per page, and only every third post unread.
    const { fetchPage } = fakeSites({
      a: Array.from({ length: 40 }, (_, n) => [post('a', `a${n}`, 1000 - n)])
    });
    const unread = (entry: ExplorePost) => Number(entry.remoteId.slice(1)) % 3 === 0;

    const capped = await openStreams(
      ['a'],
      options(fetchPage, { limit: 1, target: 40, maxRounds: 2, keep: unread })
    );
    const opened = await openStreams(
      ['a'],
      options(fetchPage, { limit: 1, target: 40, maxRounds: 2, minPosts: 3, keep: unread })
    );

    expect(capped.posts.length).toBe(1);
    expect(opened.posts.length).toBeGreaterThanOrEqual(3);
    expect(opened.hasMore).toBe(true);
  });

  it('shows nothing more once every site is exhausted', async () => {
    const { fetchPage } = fakeSites({ a: [[post('a', 'a1', 900)]] });
    const opened = await openStreams(['a'], options(fetchPage));
    const more = await fillPages(opened.streams, options(fetchPage));

    expect(more.posts).toEqual([]);
    expect(more.hasMore).toBe(false);
  });

  it('never reports a slow site after cancellation even when the request ignores abort', async () => {
    vi.useFakeTimers();
    try {
      const controller = new AbortController();
      const onSlowSite = vi.fn();
      const fetchPage: PageFetcher = () => {
        controller.abort();
        return new Promise(() => undefined);
      };
      const search = openStreams(['stuck'], options(fetchPage, { signal: controller.signal, onSlowSite }));
      await vi.runAllTimersAsync();
      expect(onSlowSite).not.toHaveBeenCalled();
      expect((await search).posts).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

  it('abandons a search the caller has aborted', async () => {
    const controller = new AbortController();
    const { fetchPage } = fakeSites({
      a: [[post('a', 'a1', 900), post('a', 'a2', 800), post('a', 'a3', 700)]]
    });
    const aborting: PageFetcher = async (siteId, page) => {
      controller.abort();
      return fetchPage(siteId, page);
    };
    const result = await openStreams(
      ['a'],
      options(aborting, { signal: controller.signal })
    );

    expect(result.posts).toEqual([]);
    expect(result.hasMore).toBe(false);
  });
});

describe('new sort', () => {
  const sort = 'new';
  it("keeps each site's own order across pages and alternates the sites", async () => {
    const { calls, fetchPage } = fakeSites({
      a: [
        [post('a', 'a1', 300), post('a', 'a2', 2000), post('a', 'a3', 50)],
        [post('a', 'a4', 1500), post('a', 'a5', 10), post('a', 'a6', 900)]
      ],
      b: [
        [post('b', 'b1', 5), post('b', 'b2', 800), post('b', 'b3', 40)],
        [post('b', 'b4', 700), post('b', 'b5', 1), post('b', 'b6', 3)]
      ]
    });
    const siteOrder = options(fetchPage, { sort });

    const opened = await openStreams(['a', 'b'], siteOrder);
    const more = await fillPages(opened.streams, siteOrder);

    expect(ids(opened.posts)).toEqual(['a1', 'b1', 'a2', 'b2', 'a3', 'b3']);
    expect(ids(more.posts)).toEqual(['a4', 'b4', 'a5', 'b5', 'a6', 'b6']);
    expect(calls).toEqual(['a:1', 'b:1', 'a:2', 'b:2']);
  });

  it('asks every site for its next page in one round', async () => {
    // Alternating means no post can be shown until every site has moved on,
    // so a round that asked one site at a time would show nothing.
    const page = (siteId: string, from: number) =>
      [from, from + 1, from + 2].map((n) => post(siteId, `${siteId}${n}`, 0));
    const { calls, fetchPage } = fakeSites({
      a: [page('a', 1), page('a', 4)],
      b: [page('b', 1), page('b', 4)]
    });
    const opened = await openStreams(
      ['a', 'b'],
      options(fetchPage, { sort: 'new' })
    );

    const more = await fillPages(
      opened.streams,
      options(fetchPage, { sort: 'new', maxRounds: 1 })
    );

    expect(calls).toEqual(['a:1', 'b:1', 'a:2', 'b:2']);
    expect(ids(more.posts)).toEqual(['a4', 'b4', 'a5', 'b5', 'a6', 'b6']);
  });
});

describe('a load larger than what is shown', () => {
  it('shows the posts asked for and keeps the rest for the next load without asking again', async () => {
    const { calls, fetchPage } = fakeSites({
      a: [Array.from({ length: 5 }, (_, n) => post('a', `a${n + 1}`, 0))]
    });
    const settings = options(fetchPage, { sort: 'new', limit: 10, target: 2 });

    const opened = await openStreams(['a'], settings);
    const second = await fillPages(opened.streams, settings);
    const third = await fillPages(second.streams, settings);

    expect(ids(opened.posts)).toEqual(['a1', 'a2']);
    expect(opened.hasMore).toBe(true);
    expect(ids(second.posts)).toEqual(['a3', 'a4']);
    expect(ids(third.posts)).toEqual(['a5']);
    expect(third.hasMore).toBe(false);
    expect(calls).toEqual(['a:1']);
  });

  it('fills the first page of unread posts from four sites whose newest 600 posts are read', async () => {
    const siteIds = ['a', 'b', 'c', 'd'];
    const limit = pageLimitForMerge('new', 40, siteIds.length, true);
    let requests = 0;
    const opened = await openStreams(siteIds, {
      sort: 'new',
      limit,
      target: 40,
      maxRounds: 5,
      minPosts: 12,
      keep: (entry) => !entry.read,
      fetchPage: async (siteId, page) => {
        requests += 1;
        return Array.from({ length: limit }, (_, index) => {
          const position = (page - 1) * limit + index;
          return { ...post(siteId, `${siteId}${position}`, 0), read: position < 600 };
        });
      }
    });

    expect(opened.posts).toHaveLength(40);
    expect(requests).toBeLessThanOrEqual(siteIds.length * 7);
  });

  it('does not end a site that answers with its own page size by a page shorter than asked', async () => {
    const { calls, fetchPage } = fakeSites({
      fa: [[post('fa', 'fa1', 0), post('fa', 'fa2', 0)], [post('fa', 'fa3', 0)], []]
    });
    const settings = options(fetchPage, { sort: 'new', limit: 100, target: 10, ownPageSize: () => true });

    const opened = await openStreams(['fa'], settings);

    expect(ids(opened.posts)).toEqual(['fa1', 'fa2', 'fa3']);
    expect(calls).toEqual(['fa:1', 'fa:2', 'fa:3']);
    expect(opened.hasMore).toBe(false);
  });
});

describe('hot sort', () => {
  const now = Date.parse('2026-09-16T12:00:00Z');

  it('ranks relative site score and age without alternating sites', () => {
    const ranked = rankHotCandidates(
      new Map([
        ['a', [
          post('a', 'a-high', 1_000, { createdAt: '2026-09-16T11:00:00Z' }),
          post('a', 'a-mid', 500, { createdAt: '2026-09-16T11:00:00Z' }),
          post('a', 'a-low', 100, { createdAt: '2026-09-16T11:00:00Z' })
        ]],
        ['b', [
          post('b', 'b-high', 10, { createdAt: '2026-09-09T12:00:00Z' }),
          post('b', 'b-low', 5, { createdAt: '2026-09-09T12:00:00Z' })
        ]]
      ]),
      now
    );
    expect(ids(ranked)).toEqual(['a-high', 'a-mid', 'b-high', 'a-low', 'b-low']);
  });

  it('lets a recent medium score beat an older top score', () => {
    const ranked = rankHotCandidates(
      new Map([
        ['a', [
          post('a', 'older', 100, { createdAt: '2026-09-09T12:00:00Z' }),
          post('a', 'recent', 50, { createdAt: '2026-09-16T12:00:00Z' }),
          post('a', 'low', 10, { createdAt: '2026-09-16T12:00:00Z' })
        ]]
      ]),
      now
    );
    expect(ids(ranked)).toEqual(['recent', 'older', 'low']);
  });

  it('requests one recent page per site and appends the next ranked group', async () => {
    const { calls, fetchPage } = fakeSites({
      a: [
        [post('a', 'a1', 100), post('a', 'a2', 50), post('a', 'a3', 20)],
        [post('a', 'a4', 200), post('a', 'a5', 70), post('a', 'a6', 30)]
      ],
      b: [
        [post('b', 'b1', 5), post('b', 'b2', 4), post('b', 'b3', 3)],
        [post('b', 'b4', 8), post('b', 'b5', 7), post('b', 'b6', 6)]
      ]
    });
    const hotOptions = options(fetchPage, { sort: 'hot', target: 1 });
    const opened = await openStreams(['a', 'b'], hotOptions);
    const more = await fillPages(opened.streams, hotOptions);

    expect(ids(opened.posts)).toEqual(['a1', 'b1', 'a2', 'b2', 'a3', 'b3']);
    expect(ids(more.posts)).toEqual(['a4', 'b4', 'a5', 'b5', 'a6', 'b6']);
    expect(calls).toEqual(['a:1', 'b:1', 'a:2', 'b:2']);
    expect(new Set(ids([...opened.posts, ...more.posts])).size).toBe(12);
  });

  it('asks a Hot site with its own page size again after a short page', async () => {
    const { calls, fetchPage } = fakeSites({
      fa: [[post('fa', 'f1', 10)], [post('fa', 'f2', 5)], []]
    });
    const hotOptions = options(fetchPage, { sort: 'hot', target: 2, ownPageSize: () => true });
    const opened = await openStreams(['fa'], hotOptions);
    expect(opened.hasMore).toBe(true);
    const more = await fillPages(opened.streams, hotOptions);
    expect(ids([...opened.posts, ...more.posts])).toEqual(['f1', 'f2']);
    expect(calls).toEqual(['fa:1', 'fa:2', 'fa:3']);
    expect(more.errors).toEqual([]);
  });

  it('keeps healthy sites when one Hot source fails', async () => {
    const { fetchPage } = fakeSites({
      a: [[post('a', 'a1', 10)]],
      b: []
    });
    const result = await openStreams(
      ['a', 'b'],
      options(fetchPage, { sort: 'hot' })
    );
    expect(ids(result.posts)).toEqual(['a1']);
    expect(result.errors).toEqual([{ siteId: 'b', error: 'b has no page 1' }]);
    expect(result.hasMore).toBe(false);
  });
});
