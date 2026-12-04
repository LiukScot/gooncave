import { expect, it } from 'vitest';

import { moved, siteTestLines } from './siteTest';

it('reports the credentials, then the cookie only when the core tested one', () => {
  expect(siteTestLines({ ok: true, status: 204 })).toEqual([{ ok: true, label: 'Credentials: OK (HTTP 204)' }]);
  expect(siteTestLines({ ok: false, status: 401, cookie: { ok: false } })).toEqual([
    { ok: false, label: 'Credentials: HTTP 401' },
    { ok: false, label: 'Session cookie: failed' }
  ]);
  expect(siteTestLines({ ok: false, error: 'Bad key', cookie: { ok: true } })[1]).toEqual({
    ok: true,
    label: 'Session cookie: OK'
  });
  expect(siteTestLines({ ok: false, error: 'Bad key' })[0].label).toBe('Credentials: Bad key');
});

it('moves a site one place in display order and refuses to leave either end', () => {
  const sites = [
    { id: 'b', sortOrder: 2 },
    { id: 'a', sortOrder: 1 },
    { id: 'c', sortOrder: 3 }
  ];
  expect(moved(sites, 'b', -1)).toEqual(['b', 'a', 'c']);
  expect(moved(sites, 'b', 1)).toEqual(['a', 'c', 'b']);
  expect(moved(sites, 'a', -1)).toBeNull();
  expect(moved(sites, 'c', 1)).toBeNull();
  expect(moved(sites, 'missing', 1)).toBeNull();
});
