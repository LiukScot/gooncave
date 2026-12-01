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
