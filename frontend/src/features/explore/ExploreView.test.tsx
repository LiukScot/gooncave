// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { toast } from 'sonner';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { ExploreView } from './ExploreView';
import { todayIso } from './popularPeriod';
import type { useExploreController } from './useExploreController';

import type { ExplorePost, ExploreSiteError } from '@/api';
import { ConfirmProvider } from '@/components/confirm-dialog';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

type Controller = ReturnType<typeof useExploreController>;

const mocks = vi.hoisted(() => ({
  controller: null as unknown,
  navigate: vi.fn(async () => undefined)
}));
vi.mock('./useExploreController', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useExploreController: () => mocks.controller
}));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ to, children }: { to: string; children: React.ReactNode }) => <a href={to}>{children}</a>,
  useLocation: () => '/app/explore',
  useNavigate: () => mocks.navigate
}));

const controllerWith = (changes: Partial<Controller>): Partial<Controller> => ({
  sitesLoading: false,
  searchableSites: [],
  disabledSiteIds: new Set(),
  siteById: new Map(),
  tagInput: '',
  tagQuery: '',
  historyTagInput: '',
  historyPeriod: 'all',
  readTrackingEnabled: true,
  unreadOnly: false,
  readHidden: false,
  newSubscriptionPosts: 0,
  sort: 'new',
  popularWindow: 'day',
  popularDate: '2020-01-01',
  posts: [],
  siteErrors: [],
  slowSites: [],
  loading: false,
  hasMore: false,
  stacks: [],
  selectedPost: null,
  hasSubscriptions: true,
  subscribedTags: [],
  subscribedPools: [],
  isFavorited: () => false,
  voteOf: () => null,
  pendingVoteKeys: new Set(),
  retrySearch: vi.fn(async () => undefined),
  enableAllSites: vi.fn(),
  searchNow: vi.fn(),
  setSort: vi.fn(),
  setPopularWindow: vi.fn(),
  stepPeriod: vi.fn(),
  toggleUnreadOnly: vi.fn(),
  ...changes
});

let root: ReturnType<typeof createRoot> | null = null;
let client: QueryClient;

const show = async (changes: Partial<Controller>) => {
  mocks.controller = controllerWith(changes);
  if (!root) {
    const container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
  }
  await act(async () =>
    root?.render(
      <QueryClientProvider client={client}>
        <ConfirmProvider><ExploreView /></ConfirmProvider>
      </QueryClientProvider>
    )
  );
};

const button = (name: string) =>
  Array.from(document.querySelectorAll('button')).find(
    (each) => each.getAttribute('aria-label') === name || each.textContent === name
  );

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  vi.stubGlobal('fetch', vi.fn(async () => Response.json({ tags: [], artists: [], recentSearches: [] })));
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('site errors', () => {
  it('offers the accounts for a refused site, and reports an offline one once', async () => {
    const error = vi.spyOn(toast, 'error').mockReturnValue('');
    const refused: ExploreSiteError = { siteId: 'a', siteName: 'A', error: 'Bad key' };
    const offline: ExploreSiteError = { siteId: 'b', siteName: 'B', error: 'Down', code: 'SITE_OFFLINE' };

    await show({ siteErrors: [refused, offline] });
    expect(error.mock.calls.map(([message]) => message)).toEqual(['A: Bad key', 'B: Down']);
    expect(error.mock.calls[0][1]?.cancel).toMatchObject({ label: 'Check accounts' });
    expect(error.mock.calls[1][1]?.cancel).toBeUndefined();

    error.mockClear();
    await show({ siteErrors: [{ ...refused }, { ...offline }] });
    expect(error.mock.calls.map(([message]) => message)).toEqual(['A: Bad key']);
  });

  it('leaves the errors already shown alone when a page adds one', async () => {
    const error = vi.spyOn(toast, 'error').mockReturnValue('');
    const dismiss = vi.spyOn(toast, 'dismiss').mockReturnValue('');
    const refused: ExploreSiteError = { siteId: 'a', siteName: 'A', error: 'Bad key' };
    const offline: ExploreSiteError = { siteId: 'c', siteName: 'C', error: 'Down', code: 'SITE_OFFLINE' };
    await show({ siteErrors: [refused, offline] });
    error.mockClear();

    await show({ siteErrors: [refused, offline, { siteId: 'd', siteName: 'D', error: 'Too slow' }] });
    expect(error.mock.calls.map(([message]) => message)).toEqual(['D: Too slow']);
    expect(dismiss).not.toHaveBeenCalled();

    await show({ siteErrors: [] });
    expect(dismiss.mock.calls.map(([id]) => id)).toEqual(
      ['a', 'c', 'd'].map((id) => `explore-site-error-${id}`)
    );
  });

  it('dismisses its errors when leaving Explore', async () => {
    vi.spyOn(toast, 'error').mockReturnValue('');
    const dismiss = vi.spyOn(toast, 'dismiss').mockReturnValue('');
    await show({ siteErrors: [{ siteId: 'a', siteName: 'A', error: 'Bad key' }] });
    act(() => root?.unmount());
    root = null;
    expect(dismiss).toHaveBeenCalledExactlyOnceWith('explore-site-error-a');
  });

  it('retries with the search now on screen, not the one that failed', async () => {
    const error = vi.spyOn(toast, 'error').mockReturnValue('');
    const siteErrors: ExploreSiteError[] = [{ siteId: 'a', siteName: 'A', error: 'Bad key' }];
    const retrySearch = vi.fn(async () => undefined);
    await show({ siteErrors });
    await show({ siteErrors, retrySearch });
    expect(error).toHaveBeenCalledOnce();

    (error.mock.calls[0][1]?.action as unknown as { onClick: () => void }).onClick();
    expect(retrySearch).toHaveBeenCalledOnce();
  });

  it('stays quiet while this device is offline', async () => {
    const error = vi.spyOn(toast, 'error').mockReturnValue('');
    vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
    await show({ siteErrors: [{ siteId: 'a', siteName: 'A', error: 'Failed' }] });
    expect(error).not.toHaveBeenCalled();
  });
});

describe('an empty list', () => {
  const site = { id: 'a', name: 'A', baseUrl: 'https://example.test' } as Controller['searchableSites'][number];

  it.each<[string, Partial<Controller>, string]>([
    ['everything so far was read', { readHidden: true, hasMore: true }, 'Everything loaded so far was already read.'],
    ['the whole search was read', { readHidden: true }, 'You have read everything this search has.'],
    ['History is off', { sort: 'history', readTrackingEnabled: false }, 'Turn on History in Extra'],
    ['nothing was read yet', { sort: 'history' }, 'show up here, newest first.'],
    ['nothing is followed', { sort: 'subscribed', hasSubscriptions: false }, 'Configure subscriptions'],
    ['no followed post is new', { sort: 'subscribed' }, 'No new posts match your subscriptions.'],
    ['no accounts configured', { noAccounts: true }, 'Connect an account'],
    ['a search is already active', { noAccounts: true, tagQuery: 'sky' }, 'No sites support this search yet.'],
    ['no site can search', {}, 'No sites support this search yet.'],
    ['nothing matches', { searchableSites: [site] }, 'No posts match this search.']
  ])('explains that %s', async (_, changes, message) => {
    await show(changes);
    expect(document.body.textContent).toContain(message);
  });

  it('keeps the subscription settings reachable offline without duplicating the setup link online', async () => {
    const online = vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
    const feed = { sort: 'subscribed', hasSubscriptions: false } as const;
    await show(feed);
    const links = () => document.querySelectorAll('a[href="/app/settings/subscriptions"]');
    expect(links()).toHaveLength(1);
    online.mockReturnValue(true);
    await act(async () => { window.dispatchEvent(new Event('online')); });
    expect(links()).toHaveLength(1);
    expect(links()[0].textContent).toContain('Configure subscriptions');
  });

  it('says the connection is slow while Subscriptions waits for its first posts', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) =>
      String(url).endsWith('/explore/subscriptions/progress')
        ? Response.json({ read: 2, total: 9, sites: ['e621', 'Rule34'], slowSites: ['e621', 'Rule34'], slowConnection: true })
        : Response.json({ tags: [], artists: [], recentSearches: [] })
    ));
    await show({ sort: 'subscribed', loading: true });
    await act(async () => { await vi.waitFor(() => expect(document.body.textContent).toContain('Your connection is slower than usual.')); });
  });

  it('says what a long Load more waits for, and that a site is slow', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) =>
      String(url).endsWith('/explore/subscriptions/progress')
        ? Response.json({ read: 0, total: 0, sites: ['e621'], slowSites: ['e621'], slowConnection: false })
        : Response.json({ tags: [], artists: [], recentSearches: [] })
    ));
    await show({ sort: 'subscribed', loading: true, hasMore: true, readHidden: true });
    await act(async () => { await vi.waitFor(() => expect(document.body.textContent).toContain(
      'Looking for older e621 posts… e621 is answering slower than usual.'
    )); });
  });

  it('clears every filter that can hide posts', async () => {
    const enableAllSites = vi.fn();
    const toggleUnreadOnly = vi.fn();
    await show({
      searchableSites: [site],
      disabledSiteIds: new Set(['a']),
      unreadOnly: true,
      enableAllSites,
      toggleUnreadOnly
    });
    act(() => button('Clear filters')?.click());
    expect(enableAllSites).toHaveBeenCalledOnce();
    expect(toggleUnreadOnly).toHaveBeenCalledOnce();
  });
});

it('steps the Score period back, and forward only up to today', async () => {
  const stepPeriod = vi.fn();
  await show({ sort: 'popular', popularDate: todayIso(), stepPeriod });
  act(() => button('Search and filter Explore, 1 active')?.click());
  expect(button('Next day')?.disabled).toBe(true);
  act(() => button('Previous day')?.click());
  expect(stepPeriod).toHaveBeenCalledWith(-1);

  await show({ sort: 'popular', popularWindow: 'all', stepPeriod });
  expect(button('Previous all')).toBeUndefined();
});

describe('actions on selected posts', () => {
  const post = (remoteId: string): ExplorePost => ({
    remoteId, siteId: 'a', siteName: 'A', engine: 'e621',
    previewUrl: '/p.png', sampleUrl: null, fileUrl: '/p.png', width: 10, height: 10,
    score: 0, rating: null, md5: null, createdAt: null, tags: [], favCount: null, uploader: null,
    fileExt: 'png', fileSize: null, favorited: false, voted: null,
    sourceUrl: '', parentId: null, hasChildren: false, poolIds: []
  });
  const posts = ['1', '2'].map(post);
  const site = { id: 'a', name: 'A', canFavorite: true, canVote: true } as Controller['searchableSites'][number];

  const select = async (changes: Partial<Controller>) => {
    vi.spyOn(toast, 'success').mockReturnValue('');
    await show({
      searchableSites: [site],
      siteById: new Map([['a', site]]),
      posts,
      stacks: posts.map((each) => [each]),
      ...changes
    });
    for (const each of posts) {
      const tile = document.querySelector(`[data-select-key="a:${each.remoteId}"]`)!;
      act(() => {
        tile.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, ctrlKey: true }));
      });
    }
    expect(document.querySelector('[role="toolbar"]')?.textContent).toContain('2 selected');
  };
  const run = (name: string) =>
    act(async () =>
      Array.from(document.querySelectorAll<HTMLButtonElement>('[role="toolbar"] button'))
        .find((each) => each.textContent === name)!
        .click()
    );

  it('favorites and unfavorites only the posts that need it', async () => {
    const toggleFavorite = vi.fn(async () => true);
    const isFavorited = (each: ExplorePost) => each.remoteId === '1';
    await select({ toggleFavorite, isFavorited });
    await run('Favorite');
    expect(toggleFavorite.mock.calls).toEqual([[posts[1], false]]);

    toggleFavorite.mockClear();
    await select({ toggleFavorite, isFavorited });
    await run('Unfavorite');
    expect(toggleFavorite).not.toHaveBeenCalled();
    const dialog = document.querySelector('[role="alertdialog"], [role="dialog"]')!;
    await act(async () =>
      Array.from(dialog.querySelectorAll('button')).find((each) => each.textContent === 'Unfavorite')!.click()
    );
    expect(toggleFavorite.mock.calls).toEqual([[posts[0], true]]);
  });

  it.each([['Vote up', 1], ['Vote down', -1]] as const)('%s skips the posts that already have that vote', async (name, score) => {
    const votePost = vi.fn(async () => true);
    await select({ votePost, voteOf: (each) => (each.remoteId === '1' ? score : null) });
    await run(name);
    expect(votePost.mock.calls).toEqual([[posts[1], score]]);
  });
});
