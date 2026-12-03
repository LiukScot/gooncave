import { afterEach, expect, test, vi } from 'vitest';

import { api, extractErrorMessage, type ExplorePost } from './api';

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

test('device startup validates the local profile without a login request', async () => {
  const profile = {
    id: 'device-owner', username: 'device-owner', libraryRoot: '/example/media',
    createdAt: '2026-01-01', updatedAt: '2026-01-01', lastLoginAt: null,
    // Every capability the core sends: one missing from the schema is dropped, hiding its feature.
    capabilities: {
      library: false, boorus: false, favorites: true, favoritesAutoSync: true, subscriptions: true,
      sourceMatching: true, tagging: true, duplicates: true, autoFavorite: true, tagRefresh: true,
      sync: true, browserSignIn: true, photoLibrary: true, shareSheet: true, openFolder: true
    }
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    expect(String(input)).toContain('/device');
    return new Response(JSON.stringify({ user: profile }));
  });
  vi.stubGlobal('fetch', fetchMock);
  await expect(api.getDeviceProfile()).resolves.toEqual(profile);
  expect(String(fetchMock.mock.calls[0]?.[0])).toContain('/device');
});

test('device startup surfaces a storage failure instead of treating it as logout', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ error: 'Check free disk space.' }), { status: 500 })));
  await expect(api.getDeviceProfile()).rejects.toThrow('Check free disk space.');
});

test('refreshFileTags follows the queued job until fresh tags are available', async () => {
  vi.useFakeTimers();
  const responses = [
    new Response(
      JSON.stringify({
        status: 'queued',
        job: { id: 'job-1', fileId: 'file-1', status: 'queued', error: null }
      }),
      { status: 202, headers: { 'Content-Type': 'application/json' } }
    ),
    new Response(
      JSON.stringify({
        job: { id: 'job-1', fileId: 'file-1', status: 'done', error: null }
      }),
      { status: 200, headers: { 'Content-Type': 'application/json' } }
    ),
    new Response(JSON.stringify({ tags: [], implied: [] }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' }
    })
  ];
  const requestedUrls: string[] = [];
  const fetchMock = vi.fn((input: RequestInfo | URL) => {
    requestedUrls.push(String(input));
    return Promise.resolve(responses.shift()!);
  });
  vi.stubGlobal('fetch', fetchMock);

  const resultPromise = api.refreshFileTags('file-1');
  await vi.advanceTimersByTimeAsync(500);
  await expect(resultPromise).resolves.toEqual({ tags: [], implied: [] });
  expect(fetchMock).toHaveBeenCalledTimes(3);
  expect(requestedUrls[1]).toContain('/files/file-1/tags/refresh/job-1');
});

test('refreshFileTags reads fresh tags after a completed core job', async () => {
  const refreshed = { tags: [{ tag: 'test_artist', category: 'artist', source: 'E621' }], implied: [] };
  const responses = [
    Response.json({ job: { id: 'core-job', fileId: 'file-1', status: 'done', error: null } }),
    Response.json(refreshed)
  ];
  const fetchMock = vi.fn(async () => responses.shift()!);
  vi.stubGlobal('fetch', fetchMock);
  await expect(api.refreshFileTags('file-1')).resolves.toEqual(refreshed);
  expect(fetchMock).toHaveBeenCalledTimes(2);
});

test('refreshFileTags surfaces a background job failure', async () => {
  vi.useFakeTimers();
  const responses = [
    new Response(
      JSON.stringify({
        job: { id: 'job-2', fileId: 'file-2', status: 'running', error: null }
      }),
      { status: 202, headers: { 'Content-Type': 'application/json' } }
    ),
    new Response(
      JSON.stringify({
        job: {
          id: 'job-2',
          fileId: 'file-2',
          status: 'error',
          error: 'Tag refresh failed'
        }
      }),
      { status: 200, headers: { 'Content-Type': 'application/json' } }
    )
  ];
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.resolve(responses.shift()!))
  );

  const resultPromise = api.refreshFileTags('file-2');
  const rejected = expect(resultPromise).rejects.toThrow('Tag refresh failed');
  await vi.advanceTimersByTimeAsync(500);
  await rejected;
});

test('extractErrorMessage shows the reason behind an uncaught server error', () => {
  const body = JSON.stringify({
    statusCode: 502,
    error: 'Bad Gateway',
    message: 'rule34.xxx asked for a CAPTCHA'
  });
  expect(extractErrorMessage(body, 'Bad Gateway')).toBe(
    'rule34.xxx asked for a CAPTCHA'
  );
});

test('extractErrorMessage keeps the error a route chose to send', () => {
  expect(
    extractErrorMessage(JSON.stringify({ error: 'Site not found' }), 'Not Found')
  ).toBe('Site not found');
});

test('explorePosts sends an all-time Score request without a date bound', async () => {
  let requestedUrl = '';
  vi.stubGlobal('fetch', vi.fn((input: RequestInfo | URL) => {
    requestedUrl = String(input);
    return Promise.resolve(new Response(JSON.stringify({ posts: [], siteErrors: [], sites: [] }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' }
    }));
  }));

  await api.explorePosts({
    tags: [], sort: 'popular', window: 'all', page: 1
  });

  const url = new URL(requestedUrl, 'http://localhost');
  expect(url.searchParams.get('window')).toBe('all');
  expect(url.searchParams.has('date')).toBe(false);
});

test('getFileContentBlob reports the server error message, not its JSON body', async () => {
  vi.stubGlobal(
    'fetch',
    vi.fn(async () =>
      new Response(JSON.stringify({ error: 'File not found' }), {
        status: 404,
        headers: { 'Content-Type': 'application/json' }
      })
    )
  );

  await expect(api.getFileContentBlob('file-1')).rejects.toMatchObject({
    message: 'File not found',
    status: 404
  });
});


test('tag vocabulary status validates states and reports a queued retry', async () => {
  vi.stubGlobal('fetch', vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) =>
    Response.json(init?.method === 'POST' ? { status: 'queued' } :
      { state: 'failed', importedAt: null, error: 'Check your connection.' })));
  await expect(api.getTagDatabaseStatus()).resolves.toEqual({ state: 'failed', importedAt: null, error: 'Check your connection.' });
  await expect(api.refreshTagDatabase()).resolves.toEqual({ status: 'queued' });
  vi.stubGlobal('fetch', vi.fn(async () => Response.json({ state: 'unknown', importedAt: null, error: null })));
  await expect(api.getTagDatabaseStatus()).rejects.toThrow();
});

test('a refused request keeps the code the favorite retry looks for', async () => {
  vi.stubGlobal('fetch', vi.fn(async () =>
    Response.json({ error: 'Too many requests', code: 'BOORU_RATE_LIMITED' }, { status: 429 })));
  await expect(api.exploreVote({ siteId: 'a', remoteId: '1', score: 1 })).rejects.toMatchObject({
    message: 'Too many requests', status: 429, code: 'BOORU_RATE_LIMITED'
  });
});

test('engine detection returns why a site was not recognized instead of failing', async () => {
  for (const [status, error] of [[422, 'unknown'], [502, 'unreachable']] as const) {
    const result = { error, message: 'No engine matched.', attempts: [] };
    vi.stubGlobal('fetch', vi.fn(async () => Response.json(result, { status })));
    await expect(api.detectBooruEngine('https://example.test')).resolves.toEqual(result);
  }
  vi.stubGlobal('fetch', vi.fn(async () => Response.json({ error: 'Storage failed' }, { status: 500 })));
  await expect(api.detectBooruEngine('https://example.test')).rejects.toThrow('Storage failed');
});

test('contentError gives the reason, or the status when the body has none', async () => {
  const responses = [
    new Response('picture'),
    Response.json({ error: 'Sync folder not reachable' }, { status: 503 }),
    new Response('<html>', { status: 502 })
  ];
  vi.stubGlobal('fetch', vi.fn(async () => responses.shift()!));
  await expect(api.contentError('file-1')).resolves.toBeNull();
  await expect(api.contentError('file-1')).resolves.toBe('Sync folder not reachable');
  await expect(api.contentError('file-1')).resolves.toBe('The device answered 502.');
});

test('explorePostPools tells unknown pools apart from no pools', async () => {
  const requested: URL[] = [];
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    requested.push(new URL(String(input), 'http://localhost'));
    return Response.json({ pools: [] });
  }));
  await api.explorePostPools({ siteId: 'a', remoteId: '1', poolIds: null });
  await api.explorePostPools({ siteId: 'a', remoteId: '1', poolIds: [] });
  expect(requested.map((url) => url.searchParams.get('poolIds'))).toEqual([null, '']);
});

test('exploreCopies leaves out posts without a preview to compare', async () => {
  let body: unknown;
  vi.stubGlobal('fetch', vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    body = JSON.parse(String(init?.body));
    return Response.json({ copies: [] });
  }));
  const post = (remoteId: string, matchPreviewUrl: string | null) =>
    ({ siteId: 'a', remoteId, matchPreviewUrl }) as ExplorePost;
  await api.exploreCopies([post('1', '/media?u=1'), post('2', null)], [post('3', null)]);
  expect(body).toMatchObject({ posts: [{ key: 'a:1' }], earlier: [] });
});

type Sent = { method: string; route: string; body: unknown; headers: Headers };

/** Answers every request with `answer` and records what each call sent, without the API base. */
const recordRequests = (answer: unknown = { suggestions: [] }) => {
  const sent: Sent[] = [];
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), 'http://localhost');
    sent.push({
      method: init?.method ?? 'GET',
      route: url.pathname.replace(/^\/api/, '') + url.search,
      body: typeof init?.body === 'string' ? JSON.parse(init.body) : undefined,
      headers: new Headers(init?.headers)
    });
    return Response.json(answer);
  }));
  return sent;
};

// The core's router answers 404 or 405 to a request a call builds wrong.
test.each<[string, () => Promise<unknown>, string, string, unknown?]>([
  ['getSources', () => api.getSources(), 'GET', '/sources'],
  ['syncFavorites', () => api.syncFavorites({ providers: ['e621'] }), 'POST', '/favorites/sync', { providers: ['e621'] }],
  ['syncFavorites with no options', () => api.syncFavorites(), 'POST', '/favorites/sync', {}],
  ['cancelFavoritesSync', () => api.cancelFavoritesSync(), 'POST', '/favorites/sync/cancel'],
  ['getFavoritesSyncStatus', () => api.getFavoritesSyncStatus(), 'GET', '/favorites/sync/status'],
  ['getCredentials', () => api.getCredentials(), 'GET', '/credentials'],
  ['updateCredential', () => api.updateCredential({ provider: 'E621', apiKey: 'key' }), 'PUT', '/credentials', { provider: 'E621', apiKey: 'key' }],
  ['getFileSiteInfo', () => api.getFileSiteInfo('f1'), 'GET', '/files/f1/site-info'],
  ['addManualTag', () => api.addManualTag('f1', 'fox', 'general'), 'POST', '/files/f1/tags/manual', { tag: 'fox', category: 'general' }],
  ['suppressFileTags', () => api.suppressFileTags('f1', ['fox']), 'POST', '/files/f1/tags/suppress', { tags: ['fox'] }],
  ['updateShortcuts', () => api.updateShortcuts({ next: 'd' }), 'PUT', '/settings/shortcuts', { bindings: { next: 'd' } }],
  ['newSubscriptionPosts', () => api.newSubscriptionPosts({ siteIds: ['a', 'b'], after: 5, unread: true }), 'GET', '/explore/subscriptions/new?sites=a%2Cb&after=5&unread=1'],
  ['newSubscriptionPosts with read posts', () => api.newSubscriptionPosts({ siteIds: ['a'], after: 0, unread: false }), 'GET', '/explore/subscriptions/new?sites=a&after=0'],
  ['subscriptionProgress', () => api.subscriptionProgress(), 'GET', '/explore/subscriptions/progress'],
  ['exploreRelations of a child', () => api.exploreRelations({ siteId: 'a', remoteId: '1', parentId: '9', hasChildren: false }), 'GET', '/explore/post-relations?siteId=a&remoteId=1&hasChildren=false&parentId=9'],
  ['exploreRelations of a parent', () => api.exploreRelations({ siteId: 'a', remoteId: '1', parentId: null, hasChildren: true }), 'GET', '/explore/post-relations?siteId=a&remoteId=1&hasChildren=true'],
  ['filePools', () => api.filePools('f1'), 'GET', '/files/f1/pools'],
  ['explorePost', () => api.explorePost('a', '1'), 'GET', '/explore/post?siteId=a&remoteId=1'],
  ['poolPage', () => api.poolPage('a', 'p1', 2), 'GET', '/explore/pool?siteId=a&poolId=p1&page=2'],
  ['exploreUnfavorite', () => api.exploreUnfavorite({ siteId: 'a', remoteId: '1' }), 'POST', '/explore/unfavorite', { siteId: 'a', remoteId: '1' }],
  ['getDuplicateScanStatus', () => api.getDuplicateScanStatus(), 'GET', '/duplicates/scan/status'],
  ['updateDuplicateSettings', () => api.updateDuplicateSettings({ enabled: false }), 'PUT', '/duplicates/settings', { enabled: false }],
  ['previewDuplicatePolicy', () => api.previewDuplicatePolicy({ style: 'favorite_all', preferredProviders: ['a'] }), 'POST', '/duplicates/policy/preview', { style: 'favorite_all', preferredProviders: ['a'] }],
  ['confirmDuplicatePolicy', () => api.confirmDuplicatePolicy('run-1'), 'POST', '/duplicates/policy/confirm', { previewId: 'run-1' }],
  ['getDuplicatePolicyStatus', () => api.getDuplicatePolicyStatus(), 'GET', '/duplicates/policy/status'],
  ['retryDuplicatePolicy', () => api.retryDuplicatePolicy(), 'POST', '/duplicates/policy/retry'],
  ['subscribePool', () => api.subscribePool('a', 'p1'), 'POST', '/settings/subscriptions/pools', { siteId: 'a', poolId: 'p1' }],
  ['unsubscribePool', () => api.unsubscribePool('a', 'p1'), 'DELETE', '/settings/subscriptions/pools', { siteId: 'a', poolId: 'p1' }],
  ['subscribeArtist', () => api.subscribeArtist('artist'), 'POST', '/settings/subscriptions/artists', { artist: 'artist' }],
  ['unsubscribeArtist', () => api.unsubscribeArtist('artist'), 'DELETE', '/settings/subscriptions/artists', { artist: 'artist' }],
  ['createBooruSite', () => api.createBooruSite({ name: 'Site', engine: 'danbooru', baseUrl: 'https://example.test' }), 'POST', '/booru-sites', { name: 'Site', engine: 'danbooru', baseUrl: 'https://example.test' }],
  ['updateBooruSite', () => api.updateBooruSite('s1', { enabled: false }), 'PUT', '/booru-sites/s1', { enabled: false }],
  ['getBooruSiteRemoval', () => api.getBooruSiteRemoval('s1'), 'GET', '/booru-sites/s1/removal'],
  ['deleteBooruSite keeps downloads by default', () => api.deleteBooruSite('s1'), 'DELETE', '/booru-sites/s1?downloaded=keep'],
  ['deleteBooruSite with its downloads', () => api.deleteBooruSite('s1', 'delete'), 'DELETE', '/booru-sites/s1?downloaded=delete'],
  ['refreshBooruSiteTags', () => api.refreshBooruSiteTags('s1'), 'POST', '/booru-sites/s1/tags/refresh'],
  ['getBooruTagRefresh', () => api.getBooruTagRefresh(), 'GET', '/booru-sites/tags/refresh'],
  ['cancelBooruTagRefresh', () => api.cancelBooruTagRefresh(), 'POST', '/booru-sites/tags/refresh/cancel'],
  ['signInBooruSite', () => api.signInBooruSite('s1'), 'POST', '/booru-sites/s1/sign-in'],
  ['testBooruSite', () => api.testBooruSite('s1'), 'POST', '/booru-sites/s1/test'],
  ['reorderBooruSites', () => api.reorderBooruSites(['b', 'a']), 'POST', '/booru-sites/reorder', { orderedIds: ['b', 'a'] }],
  ['getFolders', () => api.getFolders(), 'GET', '/folders'],
  ['restoreFile', () => api.restoreFile('abc'), 'POST', '/trash/abc/restore'],
  ['emptyTrash', () => api.emptyTrash(), 'POST', '/trash/empty'],
  ['syncNow', () => api.syncNow(), 'POST', '/sync/now'],
  ['suggestTags in the library', () => api.suggestTags('fo'), 'GET', '/tags/suggest?q=fo'],
  ['suggestTags across sites', () => api.suggestTags('fo', { scope: 'vocabulary' }), 'GET', '/tags/suggest?q=fo&scope=vocabulary']
])('%s sends its request to the core', async (_name, call, method, route, body) => {
  const sent = recordRequests();
  await call();
  expect(sent).toMatchObject([{ method, route, body }]);
});

test('updateSourceSettings sends displayInitialized only when it is known', async () => {
  const sent = recordRequests();
  await api.updateSourceSettings({ display: ['a'], targets: ['b'] });
  await api.updateSourceSettings({ display: ['a'], targets: ['b'], displayInitialized: false });
  expect(sent.map(({ body }) => body)).toEqual([
    { display: ['a'], targets: ['b'] },
    { display: ['a'], targets: ['b'], displayInitialized: false }
  ]);
});

test('startDuplicateScan sends why it runs as a header, not in the scan options', async () => {
  const sent = recordRequests();
  await api.startDuplicateScan();
  await api.startDuplicateScan({ intent: 'automatic' });
  expect(sent.map(({ headers }) => headers.get('X-Duplicate-Scan-Intent'))).toEqual(['manual', 'automatic']);
  expect(sent.map(({ body }) => body)).toEqual([{}, {}]);
});

test('getFiles sends only the options that are set', async () => {
  const fetchMock = vi.fn<(input: RequestInfo | URL) => Promise<Response>>(async () => Response.json({ files: [], total: 0 }));
  vi.stubGlobal('fetch', fetchMock);
  await api.getFiles('random', '  cat wolf ', { limit: 50, offset: 0, seed: 's', mediaType: 'VIDEO', location: 'LOCAL', fileId: 'f1' });
  await api.getFiles(undefined, '   ', { offset: 0 });
  const [full, bare] = fetchMock.mock.calls.map(([input]) => new URL(String(input), 'http://localhost'));
  expect(Object.fromEntries(full.searchParams)).toEqual({
    sort: 'random', tags: 'cat wolf', limit: '50', seed: 's', mediaType: 'VIDEO', location: 'LOCAL', fileId: 'f1'
  });
  expect(bare.search).toBe('');
  expect(bare.pathname.endsWith('/files')).toBe(true);
});
