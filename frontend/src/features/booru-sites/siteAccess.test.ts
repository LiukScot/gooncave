import { expect, it } from 'vitest';

import { accessFix, accessText, allWork, firstProblem, keyPage, siteAccess } from './siteAccess';

import type { BooruSite, SiteAccess } from '@/api';

const unchecked = { state: 'unchecked', message: null } as const;
const ok = { state: 'ok', message: null } as const;
const site = (access: SiteAccess, extra: Partial<BooruSite> = {}) =>
  ({ engine: 'gelbooru', browserSignIn: 'Rule34', hasApiKey: true, username: '4141023', access, ...extra }) as BooruSite;

it('shows the last check, unless a credential went missing since', () => {
  const saved: SiteAccess = { read: unchecked, favorites: { state: 'missing', message: 'Add your API key.' }, login: unchecked };
  const checked: SiteAccess = { read: ok, favorites: ok, login: { state: 'refused', message: 'Expired.' } };
  expect(siteAccess(site(saved), checked)).toEqual({
    read: ok,
    favorites: saved.favorites,
    login: checked.login
  });
  expect(siteAccess(site(saved), undefined)).toEqual(saved);
});

it('keeps a facet the site does not have away even when a check names it', () => {
  const saved: SiteAccess = { read: unchecked, favorites: null, login: null };
  expect(siteAccess(site(saved), { read: ok, favorites: ok, login: ok })).toEqual({ read: ok, favorites: null, login: null });
});

it('says what works, else the reason, and finds the first problem', () => {
  expect(accessText('login', ok, 'demo')).toBe('Signed in as demo.');
  expect(accessText('login', ok, null)).toBe('Signed in.');
  expect(accessText('read', unchecked, null)).toBe('Not checked yet.');
  expect(accessText('read', { state: 'refused', message: 'HTTP 401' }, null)).toBe('HTTP 401');
  expect(
    firstProblem({ read: ok, favorites: { state: 'missing', message: 'Add your API key.' }, login: { state: 'refused', message: 'x' } })
  ).toBe('Add your API key.');
  expect(firstProblem({ read: unchecked, favorites: null, login: null })).toBeNull();
});

it('puts the button that fixes each line beside it', () => {
  const missing = { state: 'missing', message: 'm' } as const;
  const refused = { state: 'refused', message: 'r' } as const;
  const rule34 = { engine: 'gelbooru', browserSignIn: 'Rule34', hasApiKey: false, username: null } as const;
  expect(accessFix('read', ok, rule34, true)).toBeNull();
  expect(accessFix('read', unchecked, rule34, true)).toBeNull();
  expect(accessFix('read', missing, rule34, true)).toBe('key-page');
  expect(accessFix('read', refused, rule34, true)).toBe('check');
  expect(accessFix('favorites', missing, rule34, true)).toBe('key-page');
  expect(accessFix('favorites', missing, { ...rule34, hasApiKey: true, username: '1' }, true)).toBe('sign-in');
  expect(accessFix('login', missing, rule34, true)).toBe('sign-in');
  expect(accessFix('login', missing, rule34, false)).toBe('credentials');
  const danbooru = { engine: 'danbooru', browserSignIn: null, hasApiKey: false, username: null } as const;
  expect(accessFix('read', missing, danbooru, true)).toBe('credentials');
  expect(accessFix('favorites', refused, danbooru, true)).toBe('credentials');
});

it('opens the account options page of the site, not its API host', () => {
  expect(keyPage('https://api.rule34.xxx')).toBe('https://rule34.xxx/index.php?page=account&s=options');
  expect(keyPage('https://gelbooru.com/')).toBe('https://gelbooru.com/index.php?page=account&s=options');
});

it('sums up a site only when every line it has works', () => {
  expect(allWork({ read: ok, favorites: ok, login: null })).toBe('Read and favorites work');
  expect(allWork({ read: ok, favorites: ok, login: ok })).toBe('Read, favorites and login work');
  expect(allWork({ read: ok, favorites: null, login: null })).toBe('Read works');
  expect(allWork({ read: ok, favorites: { state: 'unchecked', message: null }, login: null })).toBeNull();
});
