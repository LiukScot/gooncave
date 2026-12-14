// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { rememberExploreQuery, writeExploreSnapshot } from './exploreSnapshot';
import { useExploreController } from './useExploreController';

import {
  BLACKLIST_DEFAULTS,
  EXTRA_SETTINGS_DEFAULTS,
  type BooruSite,
  type ExploreFeed,
  type ExplorePost
} from '@/api';
import { ConfirmProvider } from '@/components/confirm-dialog';
import { queueRead } from '@/features/read-marks/readQueue';
import { writeUnreadOnly } from '@/features/read-marks/unreadOnly';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const router = vi.hoisted(() => ({
  location: { pathname: '/app/explore', search: {} },
  navigate: vi.fn(async () => undefined),
  router: { history: { back: vi.fn() } }
}));
vi.mock('@tanstack/react-router', () => ({
  useLocation: () => router.location,
  useNavigate: () => router.navigate,
  useRouter: () => router.router
}));

const PAGE_SIZE = 40;

const site: BooruSite = {
  id: 'site',
  name: 'Site',
  engine: 'danbooru',
  baseUrl: 'https://example.test',
  username: 'reader',
  hasApiKey: true,
  hasSessionCookie: false,
  isPreset: false,
  access: { read: { state: 'unchecked', message: null }, favorites: null, login: null },
  presetKey: null,
  enabled: true,
  siteAutoSyncMidnight: false,
  siteReverseSyncEnabled: false,
  siteAutoFavEnabled: false,
  sortOrder: 0,
  createdAt: '2026-01-01T00:00:00.000Z',
  updatedAt: '2026-01-01T00:00:00.000Z',
  engineCredentialSchema: 'username+apikey',
  engineSupportsSessionCookie: false,
  browserSignIn: null
};

const post = (remoteId: string, changes: Partial<ExplorePost> = {}): ExplorePost => ({
  remoteId,
  previewUrl: null,
  sampleUrl: null,
  fileUrl: null,
  width: null,
  height: null,
  score: 10,
  rating: null,
  md5: null,
  createdAt: null,
  tags: [],
  favCount: null,
  uploader: null,
  fileExt: null,
  fileSize: null,
  favorited: false,
  voted: null,
  siteId: 'site',
  siteName: 'Site',
  engine: 'danbooru',
  sourceUrl: 'https://example.test/posts/' + remoteId,
  parentId: null,
  hasChildren: false,
  poolIds: [],
  ...changes
});

const fullPage = (prefix: string) =>
  Array.from({ length: PAGE_SIZE }, (_, index) => post(`${prefix}${index}`));

type Call = { path: string; query: URLSearchParams; body: Record<string, unknown> };
type Answer = (call: Call) => unknown;

let answers: Record<string, Answer>;
let calls: Call[];
let controller: ReturnType<typeof useExploreController>;
let root: ReturnType<typeof createRoot> | null = null;
/** Renders the harness again, as a router does when the URL changes. */
let rerender: () => Promise<void>;

const callsTo = (path: string) => calls.filter((call) => call.path === path);

const waitFor = async (predicate: () => boolean) => {
  await act(() => vi.waitFor(() => {
    if (!predicate()) throw new Error('Condition was not met');
  }));
};

const deferred = <T,>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
};

const open = async (feed?: ExploreFeed) => {
  function Harness() {
    controller = useExploreController({ feed });
    return null;
  }
  root = createRoot(document.createElement('div'));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  rerender = async () =>
    act(async () =>
      root?.render(
        <QueryClientProvider client={client}>
          <ConfirmProvider><Harness /></ConfirmProvider>
        </QueryClientProvider>
      )
    );
  await rerender();
  await waitFor(() => !controller.sitesLoading && !controller.loading);
};

const close = () => {
  act(() => root?.unmount());
  root = null;
};

const shown = () => controller.posts.map(({ remoteId }) => remoteId);

beforeEach(() => {
  writeExploreSnapshot(null);
  writeUnreadOnly('explore', false);
  rememberExploreQuery({
    tagInput: '',
    tagQuery: '',
    sort: 'new',
    popularWindow: 'day',
    popularDate: '2026-01-01',
    disabledSiteIds: []
  });
  calls = [];
  router.location = { pathname: '/app/explore', search: {} };
  router.navigate.mockClear();
  router.router.history.back.mockClear();
  answers = {
    '/device': () => ({
      user: {
        id: 'owner', username: 'owner', libraryRoot: '/library',
        createdAt: '', updatedAt: '', lastLoginAt: null,
        capabilities: { library: true, boorus: true }
      }
    }),
    '/booru-sites': () => ({ sites: [site] }),
    '/booru-sites/engines': () => ({
      engines: [{
        type: 'danbooru',
        credentialSchema: 'username+apikey',
        defaultCapabilities: { favorites: true, tags: true, sourceMatch: true, search: true, vote: true },
        supportedExploreSorts: ['new', 'hot', 'popular'],
        supportsExploreTagSearch: true,
        supportsSessionCookie: false,
        supportsRelations: true,
        supportsPools: true
      }],
      presets: []
    }),
    '/settings/blacklist': () => BLACKLIST_DEFAULTS,
    '/settings/extra': () => ({ ...EXTRA_SETTINGS_DEFAULTS, readTrackingEnabled: false }),
    '/settings/explore': () => ({ recentSearches: [] }),
    '/settings/subscriptions/tags': () => ({ tags: ['fox'], artists: [] }),
    '/settings/subscriptions/pools': () => ({ pools: [] }),
    '/duplicates/settings': () => ({ enabled: false, style: null, preferredProviders: [] }),
    '/explore/posts': () => ({ posts: [post('1')], siteErrors: [], sites: ['site'] }),
    '/explore/totals': () => ({ totals: { site: 51_234 } }),
    '/explore/vote': () => ({ ok: true }),
    '/explore/favorite': () => ({ ok: true, fileId: null, voteError: null }),
    '/explore/unfavorite': () => ({ ok: true, removedLocalFile: false }),
    '/read-marks/history/remove': () => ({ removed: 1 }),
    // Why a feed loads from its first page goes to the app log.
    '/report/window-error': () => ({ ok: true })
  };
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), 'http://localhost');
    const call: Call = {
      path: url.pathname.replace(/^\/api/, ''),
      query: url.searchParams,
      body: init?.body ? JSON.parse(String(init.body)) as Record<string, unknown> : {}
    };
    calls.push(call);
    const answer = answers[call.path];
    if (!answer) throw new Error(`Unexpected request to ${call.path}`);
    const result = await answer(call);
    return result instanceof Response ? result : Response.json(result);
  }));
});

afterEach(() => {
  close();
  writeExploreSnapshot(null);
  vi.unstubAllGlobals();
});

describe('search results', () => {
  it('counts the posts the search finds on its sites, not the ones loaded', async () => {
    await open();
    await waitFor(() => controller.countLabel !== undefined);
    expect(controller.countLabel).toBe(`${(51_234).toLocaleString()} posts`);
    expect(callsTo('/explore/totals')[0].query.get('sites')).toBe('site');
  });

  it('appends the next page without repeats or blacklisted posts', async () => {
    answers['/settings/blacklist'] = () => ({ ...BLACKLIST_DEFAULTS, tags: ['gore'] });
    answers['/explore/posts'] = ({ query }) => ({
      posts: query.get('page') === '1'
        ? fullPage('a')
        : [post('a0'), post('hidden', { tags: [{ tag: 'gore', category: 'general' }] }), post('b')],
      siteErrors: [],
      sites: ['site']
    });
    await open();
    const first = shown();
    expect(first).toHaveLength(PAGE_SIZE);
    expect(controller.hasMore).toBe(true);

    await act(async () => { await controller.loadMore(); });

    expect(shown()).toEqual([...first, 'b']);
    expect(controller.hasMore).toBe(false);
  });

  it('keeps a newer search when an older one answers late', async () => {
    await open();
    const late = deferred<unknown>();
    answers['/explore/posts'] = ({ query }) =>
      query.get('tags') === 'old'
        ? late.promise
        : { posts: [post('new')], siteErrors: [], sites: ['site'] };
    act(() => controller.searchNow('old'));
    await waitFor(() => callsTo('/explore/posts').some(({ query }) => query.get('tags') === 'old'));
    act(() => controller.searchNow('new'));
    await waitFor(() => shown()[0] === 'new');

    await act(async () => late.resolve({ posts: [post('old')], siteErrors: [], sites: ['site'] }));

    expect(shown()).toEqual(['new']);
    expect(controller.loading).toBe(false);
  });

  it('keeps loading a search that replaced one waiting for read marks', async () => {
    answers['/settings/extra'] = () => ({ ...EXTRA_SETTINGS_DEFAULTS, readTrackingEnabled: true });
    writeUnreadOnly('explore', true);
    await open();
    const marks = deferred<unknown>();
    answers['/read-marks'] = () => marks.promise;
    queueRead('post', 'site:1');
    act(() => controller.toggleSite('site'));
    await waitFor(() => callsTo('/read-marks').length === 1);
    calls = [];
    answers['/explore/posts'] = () => new Promise(() => {});
    act(() => controller.toggleSite('site'));

    await act(async () => marks.resolve({ marked: 1 }));
    await waitFor(() => callsTo('/explore/posts').length === 1);

    expect(controller.loading).toBe(true);
  });

  it('stops loading and asks nothing when every site is turned off', async () => {
    await open();
    calls = [];
    // The reload has no request to wait for: settling its promises is enough.
    await act(async () => controller.toggleSite('site'));

    expect(controller.loading).toBe(false);
    expect(shown()).toEqual([]);
    expect(callsTo('/explore/posts')).toEqual([]);
  });

  it('says which site failed and why', async () => {
    answers['/explore/posts'] = () => ({
      posts: [],
      siteErrors: [{ siteId: 'site', siteName: 'Site', error: 'Site is down', code: 'SITE_OFFLINE' }],
      sites: ['site']
    });
    await open();
    expect(controller.siteErrors).toEqual([
      { siteId: 'site', siteName: 'Site', error: 'Site is down', code: 'SITE_OFFLINE' }
    ]);
  });

  it('shows the same posts on return and carries on from the next page', async () => {
    answers['/explore/posts'] = ({ query }) => ({
      posts: query.get('page') === '1' ? fullPage('a') : [post('b')],
      siteErrors: [],
      sites: ['site']
    });
    await open();
    const first = shown();
    close();
    calls = [];

    await open();
    expect(shown()).toEqual(first);
    expect(callsTo('/explore/posts')).toHaveLength(0);

    await act(async () => { await controller.loadMore(); });
    expect(callsTo('/explore/posts').map(({ query }) => query.get('page'))).toEqual(['2']);
    expect(shown()).toEqual([...first, 'b']);
  });
});

describe('what runs the search again', () => {
  beforeEach(() => {
    const other = { ...site, id: 'other', name: 'Other' };
    answers['/booru-sites'] = () => ({ sites: [site, other] });
    answers['/settings/extra'] = () => ({ ...EXTRA_SETTINGS_DEFAULTS, readTrackingEnabled: true });
    answers['/read-marks/history'] = () => ({ posts: [post('1')], nextCursor: null });
    rememberExploreQuery({
      tagInput: '',
      tagQuery: '',
      sort: 'popular',
      popularWindow: 'week',
      popularDate: '2026-01-15',
      disabledSiteIds: []
    });
  });

  it.each<[string, () => void]>([
    ['the tags', () => controller.searchNow('fox')],
    ['the order', () => controller.setSort('hot')],
    ['the Score window', () => controller.setPopularWindow('month')],
    ['the Score period', () => controller.stepPeriod(-1)],
    ['the sites', () => controller.toggleSite('other')],
    ['Unread only', () => controller.toggleUnreadOnly()]
  ])('changing %s searches again', async (_, change) => {
    await open();
    calls = [];
    act(change);
    await waitFor(() => callsTo('/explore/posts').length > 0);
  });

  it.each<[string, () => void, string, string | null]>([
    ['the tags', () => controller.searchHistoryNow('Fox'), 'tags', 'fox'],
    ['the period', () => controller.setHistoryPeriod('week'), 'since', null]
  ])('changing %s of History loads it again', async (_, change, name, value) => {
    await open('history');
    calls = [];
    act(change);
    await waitFor(() => callsTo('/read-marks/history').length > 0);
    const sent = callsTo('/read-marks/history')[0].query.get(name);
    if (value === null) expect(sent).toBeTruthy();
    else expect(sent).toBe(value);
  });

  it('leaves the Explore results alone when a History filter changes', async () => {
    await open();
    calls = [];
    await act(async () => {
      controller.searchHistoryNow('fox');
      controller.setHistoryPeriod('week');
    });
    expect(controller.loading).toBe(false);
    expect(callsTo('/explore/posts')).toHaveLength(0);
  });
});

describe('feeds', () => {
  it.each([
    ['subscribed', '/explore/subscriptions', 'subscriptions', 'Subscriptions'],
    ['history', '/read-marks/history', 'history', 'History']
  ] as const)('says why %s could not open', async (feed, path, siteId, siteName) => {
    answers[path] = () => Response.json({ error: 'Feed unavailable' }, { status: 503 });
    await open(feed);
    expect(shown()).toEqual([]);
    expect(controller.siteErrors).toEqual([{ siteId, siteName, error: 'Feed unavailable' }]);
  });

  it('continues Subscriptions from its cursor and keeps the posts when a page fails', async () => {
    answers['/explore/subscriptions'] = ({ query }) =>
      query.get('cursor')
        ? Response.json({ error: 'Feed unavailable' }, { status: 503 })
        : { posts: fullPage('s'), hasMore: true, nextCursor: 'next', newestAt: 5, siteErrors: [] };
    await open('subscribed');
    const first = shown();

    await act(async () => { await controller.loadMore(); });

    expect(callsTo('/explore/subscriptions').map(({ query }) => query.get('cursor'))).toEqual([null, 'next']);
    expect(shown()).toEqual(first);
    expect(controller.siteErrors).toMatchObject([{ siteName: 'Subscriptions', error: 'Feed unavailable' }]);

    answers['/explore/subscriptions'] = () =>
      ({ posts: [post('later')], hasMore: false, nextCursor: null, newestAt: null, siteErrors: [] });
    await act(async () => { await controller.loadMore(); });
    expect(callsTo('/explore/subscriptions').at(-1)?.query.get('cursor')).toBe('next');
    expect(shown()).toEqual([...first, 'later']);
  });

  it.each([
    ['the first page', [post('new'), post('seen', { read: true })], [post('later')]],
    ['a later page', [post('new')], [post('later'), post('seen', { read: true })]]
  ])('says when Unread only hid read posts from %s of Subscriptions', async (_, first, next) => {
    answers['/settings/extra'] = () => ({ ...EXTRA_SETTINGS_DEFAULTS, readTrackingEnabled: true });
    writeUnreadOnly('explore', true);
    answers['/explore/subscriptions'] = ({ query }) =>
      query.get('cursor')
        ? { posts: next, hasMore: false, nextCursor: null, newestAt: null, siteErrors: [] }
        : { posts: first, hasMore: true, nextCursor: 'next', newestAt: 5, siteErrors: [] };
    await open('subscribed');
    await act(async () => { await controller.loadMore(); });

    expect(shown()).toEqual(['new', 'later']);
    expect(controller.readHidden).toBe(true);
  });

  it('continues History from its cursor and drops the entries removed from it', async () => {
    answers['/read-marks/history'] = ({ query }) =>
      query.get('cursor')
        ? { posts: [post('2')], nextCursor: null }
        : { posts: [post('1')], nextCursor: 'next' };
    await open('history');
    await act(async () => { await controller.loadMore(); });
    expect(shown()).toEqual(['1', '2']);
    expect(controller.hasMore).toBe(false);

    await act(async () => controller.removeFromHistory([controller.posts[0]]));

    expect(callsTo('/read-marks/history/remove')[0].body).toEqual({ entries: ['site:1'] });
    expect(shown()).toEqual(['2']);
  });
});

describe('votes', () => {
  it('takes back a vote and its points when the site refuses it', async () => {
    const answer = deferred<Response>();
    answers['/explore/vote'] = () => answer.promise;
    await open();
    let saved: Promise<boolean> | undefined;
    act(() => { saved = controller.votePost(controller.posts[0], 1); });
    expect(controller.voteOf(controller.posts[0])).toBe(1);
    expect(controller.posts[0].score).toBe(11);

    await act(async () => {
      answer.resolve(Response.json({ error: 'No' }, { status: 403 }));
      expect(await saved).toBe(false);
    });

    expect(controller.voteOf(controller.posts[0])).toBeNull();
    expect(controller.posts[0].score).toBe(10);
    expect(controller.pendingVoteKeys.size).toBe(0);
  });

  it('keeps each post busy until its own vote is saved', async () => {
    const sent = new Map<unknown, ReturnType<typeof deferred<unknown>>>();
    answers['/explore/posts'] = () =>
      ({ posts: [post('1'), post('2')], siteErrors: [], sites: ['site'] });
    answers['/explore/vote'] = ({ body }) => {
      const answer = deferred<unknown>();
      sent.set(body.remoteId, answer);
      return answer.promise;
    };
    await open();
    act(() => {
      for (const each of controller.posts) void controller.votePost(each, 1);
    });
    await waitFor(() => sent.size === 2);
    expect([...controller.pendingVoteKeys]).toEqual(['site:1', 'site:2']);

    await act(async () => sent.get('1')!.resolve({ ok: true }));
    expect([...controller.pendingVoteKeys]).toEqual(['site:2']);
    await act(async () => sent.get('2')!.resolve({ ok: true }));
    expect(controller.pendingVoteKeys.size).toBe(0);
  });

  it('removes the vote when the same button is pressed again', async () => {
    answers['/explore/posts'] = () =>
      ({ posts: [post('1', { voted: 1 })], siteErrors: [], sites: ['site'] });
    await open();
    await act(async () => { await controller.votePost(controller.posts[0], 1); });
    expect(callsTo('/explore/vote')[0].body).toMatchObject({ score: 0, previousScore: 1 });
    expect(controller.posts[0].score).toBe(9);
  });
});

describe('favorites', () => {
  it('sends one request for rapid clicks that end on favorited', async () => {
    await open();
    const target = controller.posts[0];
    await act(async () => {
      await Promise.all([
        controller.toggleFavorite(target, false),
        controller.toggleFavorite(target, true),
        controller.toggleFavorite(target, false)
      ]);
    });
    expect(callsTo('/explore/favorite')).toHaveLength(1);
    expect(callsTo('/explore/unfavorite')).toHaveLength(0);
    expect(controller.isFavorited(controller.posts[0])).toBe(true);
    expect(controller.pendingFavoriteKey).toBeNull();
  });

  it('takes back the heart, the automatic vote and its points when favoriting fails', async () => {
    const answer = deferred<Response>();
    answers['/explore/favorite'] = () => answer.promise;
    await open();
    let saved: Promise<boolean> | undefined;
    act(() => { saved = controller.toggleFavorite(controller.posts[0], false); });
    expect(controller.isFavorited(controller.posts[0])).toBe(true);
    expect(controller.voteOf(controller.posts[0])).toBe(1);
    expect(controller.posts[0].score).toBe(11);

    await act(async () => {
      answer.resolve(Response.json({ error: 'No' }, { status: 403 }));
      expect(await saved).toBe(false);
    });

    expect(callsTo('/explore/favorite')[0].body).toMatchObject({ autoVote: true });
    expect(controller.isFavorited(controller.posts[0])).toBe(false);
    expect(controller.voteOf(controller.posts[0])).toBeNull();
    expect(controller.posts[0].score).toBe(10);
  });

  it('sends a vote chosen while favoriting once the favorite is saved', async () => {
    const answer = deferred<unknown>();
    answers['/explore/favorite'] = () => answer.promise;
    await open();
    let saved: Promise<boolean> | undefined;
    act(() => { saved = controller.toggleFavorite(controller.posts[0], false); });
    await waitFor(() => callsTo('/explore/favorite').length === 1);
    await act(async () => { await controller.votePost(controller.posts[0], -1); });
    expect(callsTo('/explore/vote')).toHaveLength(0);

    await act(async () => {
      answer.resolve({ ok: true, fileId: null, voteError: null });
      await saved;
    });

    expect(callsTo('/explore/vote').map(({ body }) => body.score)).toEqual([-1]);
    expect(controller.voteOf(controller.posts[0])).toBe(-1);
    expect(controller.posts[0].score).toBe(9);
  });
});

describe('the open post', () => {
  it('puts the post in the URL and goes back in history to close it', async () => {
    await open();

    act(() => controller.openPost(controller.posts[0]));
    await waitFor(() => router.navigate.mock.calls.length > 0);
    expect(router.navigate).toHaveBeenLastCalledWith(expect.objectContaining({ replace: false }));
    router.location = { pathname: '/app/explore', search: { post: 'site:1' } };
    await rerender();

    act(() => controller.closeDetail(false));
    // Popping the entry pushed on open, so opening and closing adds no history.
    expect(router.router.history.back).toHaveBeenCalledTimes(1);
    expect(controller.selectedPost?.remoteId).toBe('1');
    router.location = { pathname: '/app/explore', search: {} };
    await rerender();
    expect(controller.selectedPost).toBeNull();
  });

  it('opens a Gallery file in the Gallery', async () => {
    answers['/explore/posts'] = () => ({
      posts: [post('1', { siteId: 'library', libraryFileId: 'file-1' })],
      siteErrors: [],
      sites: ['site']
    });
    await open();

    act(() => controller.openPost(controller.posts[0]));

    expect(router.navigate).toHaveBeenCalledWith({
      to: '/app/gallery',
      search: { fileId: 'file-1', fs: undefined }
    });
    expect(controller.selectedPost).toBeNull();
  });
});

describe('favorite every matched copy', () => {
  it('favorites the posts that match a Gallery file', async () => {
    answers['/duplicates/settings'] = () =>
      ({ enabled: true, style: 'favorite_all', preferredProviders: [] });
    answers['/explore/posts'] = () => ({
      posts: [
        post('1', { matchPreviewUrl: 'https://example.test/1.jpg' }),
        post('2', { matchPreviewUrl: 'https://example.test/2.jpg' })
      ],
      siteErrors: [],
      sites: ['site']
    });
    answers['/explore/gallery-matches'] = () => ({ keys: ['site:2'] });
    await open();

    await waitFor(() => callsTo('/explore/favorite').length === 1);

    expect(callsTo('/explore/gallery-matches')[0].body.posts).toEqual([
      expect.objectContaining({ key: 'site:1' }),
      expect.objectContaining({ key: 'site:2' })
    ]);
    expect(callsTo('/explore/favorite')[0].body).toMatchObject({ remoteId: '2' });
    expect(controller.isFavorited(controller.posts[1])).toBe(true);
    expect(controller.isFavorited(controller.posts[0])).toBe(false);
  });
});
