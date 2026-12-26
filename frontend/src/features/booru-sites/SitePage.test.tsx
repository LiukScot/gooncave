// @vitest-environment happy-dom

import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { SitePage } from './SitePage';

import type { BooruSite, SiteAccess } from '@/api';

const m = vi.hoisted(() => ({
  sites: [] as unknown[],
  check: { data: undefined as unknown, isFetching: false, error: null, refetch: vi.fn(async () => undefined) },
  actions: {
    error: null,
    clearError: vi.fn(),
    saving: false,
    signingInId: null,
    refreshProgress: null,
    toggle: vi.fn(async () => undefined),
    saveCredentials: vi.fn(),
    signIn: vi.fn(async () => true),
    remove: vi.fn(async () => true),
    refreshTags: vi.fn(async () => undefined),
    stopRefresh: vi.fn()
  },
  features: { favorites: true, automaticFavorites: true, autoFavorite: true, tagRefresh: true, signIn: true },
  navigate: vi.fn(async () => undefined)
}));
vi.mock('@/hooks/booru-sites', () => ({
  useBooruSites: () => ({ data: m.sites, isLoading: false }),
  useBooruEngineCatalog: () => ({ data: { engines: [{
    type: 'gelbooru', credentialSchema: 'userid+apikey',
    defaultCapabilities: { favorites: true, vote: false },
    supportedExploreSorts: ['new', 'hot', 'popular'],
    supportsExploreTagSearch: true, supportsRelations: true, supportsPools: false
  }, {
    type: 'e621', defaultCapabilities: { favorites: true, vote: true },
    supportedExploreSorts: ['new', 'hot', 'popular'],
    supportsExploreTagSearch: true, supportsRelations: true, supportsPools: true
  }] } }),
  useSiteAccessCheck: () => m.check
}));
vi.mock('./useSiteActions', () => ({ useSiteActions: () => m.actions, useSiteFeatures: () => m.features }));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ children }: { children: ReactNode }) => <a href="/app/settings/accounts">{children}</a>,
  useNavigate: () => m.navigate
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const access: SiteAccess = {
  read: { state: 'unchecked', message: null },
  favorites: { state: 'missing', message: 'Add your API key.' },
  login: { state: 'missing', message: 'Not signed in.' }
};
const rule34 = {
  id: 's1',
  name: 'Rule34',
  engine: 'gelbooru',
  baseUrl: 'https://api.rule34.xxx',
  username: null,
  hasApiKey: false,
  hasSessionCookie: false,
  engineSupportsSessionCookie: true,
  browserSignIn: 'Rule34',
  enabled: true,
  siteAutoSyncMidnight: false,
  siteReverseSyncEnabled: false,
  siteAutoFavEnabled: false,
  access
} as BooruSite;

beforeEach(() => {
  m.sites = [rule34];
  m.check.data = undefined;
  m.features = { favorites: true, automaticFavorites: true, autoFavorite: true, tagRefresh: true, signIn: true };
  vi.clearAllMocks();
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const render = async () => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root?.render(<SitePage siteId="s1" />));
  return container;
};
const button = (name: string) =>
  [...document.querySelectorAll('button')].find((b) => b.textContent?.trim() === name);

it('asks the site once on opening and puts each fix beside its line', async () => {
  m.check.data = { ...access, read: { state: 'missing', message: 'The site needs your User ID and API key to search.' } };
  const page = await render();
  expect(m.check.refetch).toHaveBeenCalledOnce();
  expect(page.textContent).toContain('The site needs your User ID and API key to search.');
  const keyLinks = [...page.querySelectorAll('a')].filter((a) => a.textContent === 'Open the key page');
  expect(keyLinks.map((a) => a.href)).toEqual([
    'https://rule34.xxx/index.php?page=account&s=options',
    'https://rule34.xxx/index.php?page=account&s=options'
  ]);
  await act(async () => button('Sign in to Rule34')!.click());
  expect(m.actions.signIn).toHaveBeenCalledWith(rule34);
  expect(m.check.refetch).toHaveBeenCalledTimes(2);
});

it('offers to paste the cookie where the app cannot open a sign-in window', async () => {
  m.features = { ...m.features, signIn: false };
  const page = await render();
  expect(button('Sign in to Rule34')).toBeUndefined();
  expect(page.querySelector('#site-s1-session-cookie')).not.toBeNull();
  const focus = vi.spyOn(HTMLInputElement.prototype, 'focus');
  await act(async () => button('Enter credentials')!.click());
  expect(focus).toHaveBeenCalled();
});

it('switches options by key, keeps a missing feature visible, and leaves after deleting', async () => {
  m.features = { ...m.features, tagRefresh: false, automaticFavorites: false };
  const page = await render();
  await act(async () => page.querySelector<HTMLInputElement>('#s1-siteReverseSyncEnabled')!.click());
  expect(m.actions.toggle).toHaveBeenCalledWith(rule34, 'siteReverseSyncEnabled');
  expect(page.querySelector<HTMLInputElement>('#s1-siteAutoSyncMidnight')!.disabled).toBe(true);
  expect(button('Re-fetch tags')!.disabled).toBe(true);
  await act(async () => button('Delete site')!.click());
  expect(m.navigate).toHaveBeenCalledWith({ to: '/app/settings/accounts' });
});

it('leads back to Accounts when the site is gone', async () => {
  m.sites = [];
  const page = await render();
  expect(page.textContent).toContain('This site is no longer in your accounts.');
  expect(m.check.refetch).not.toHaveBeenCalled();
});

it('checks again after a refusal and counts a running tag re-read', async () => {
  const saved = { state: 'unchecked', message: null } as const;
  m.sites = [
    {
      ...rule34,
      hasApiKey: true,
      username: '4141023',
      hasSessionCookie: true,
      access: { read: saved, favorites: saved, login: saved }
    }
  ];
  m.check.data = {
    read: { state: 'refused', message: 'The site could not be reached.' },
    favorites: { state: 'unchecked', message: 'Not checked, because reading posts failed.' },
    login: { state: 'ok', message: null }
  };
  const progress = { siteId: 's1', status: 'running', processed: 3, total: 10, updated: 2, failed: 1 };
  Object.assign(m.actions, { refreshProgress: progress });
  const page = await render();
  expect(page.textContent).toContain('Signed in as 4141023.');
  expect(page.textContent).toContain('Re-reading tags 3/10 · 2 updated · 1 failed');
  await act(async () => button('Check again')!.click());
  await act(async () => page.querySelector<HTMLButtonElement>('button[aria-label="Check again"]')!.click());
  expect(m.check.refetch).toHaveBeenCalledTimes(3);
  await act(async () => button('Stop')!.click());
  expect(m.actions.stopRefresh).toHaveBeenCalledOnce();
  await act(async () => page.querySelector<HTMLInputElement>('#s1-enabled')!.click());
  expect(m.actions.toggle).toHaveBeenCalledWith(m.sites[0], 'enabled');
  Object.assign(m.actions, { refreshProgress: null });
});

it('sums up a site where everything works and opens its fields on Change', async () => {
  const ok = { state: 'ok', message: null } as const;
  m.sites = [{ ...rule34, hasApiKey: true, username: '4141023', hasSessionCookie: true, access: { read: ok, favorites: ok, login: ok } }];
  m.check.data = { read: ok, favorites: ok, login: ok };
  const page = await render();
  expect(page.textContent).toContain('Read, favorites and login work');
  expect(page.textContent).not.toContain('Searches and reads posts.');
  expect(page.querySelector('.credential-form')).toBeNull();
  expect(page.textContent).toContain('User ID4141023');
  await act(async () => button('Sign in again')!.click());
  expect(m.actions.signIn).toHaveBeenCalledOnce();
  await act(async () => button('Change')!.click());
  expect(page.querySelector('.credential-form')).not.toBeNull();
  m.actions.saveCredentials.mockResolvedValueOnce(m.sites[0]);
  await act(async () => button('Save and check')!.click());
  expect(m.actions.saveCredentials).toHaveBeenCalledOnce();
  expect(page.querySelector('.credential-form')).toBeNull();
});

it('shows FurAffinity sign-in in place of a credential form that would have no field', async () => {
  const furAffinity = { ...rule34, name: 'FurAffinity', engine: 'furaffinity', baseUrl: 'https://www.furaffinity.net', browserSignIn: 'FurAffinity' };
  m.sites = [furAffinity];
  const page = await render();
  expect(page.querySelector('.credential-form')).toBeNull();
  expect(button('Sign in')).toBeDefined();
  expect(button('Change')).toBeUndefined();

  const ok = { state: 'ok', message: null } as const;
  m.sites = [{ ...furAffinity, hasSessionCookie: true, access: { read: ok, favorites: ok, login: ok } }];
  m.check.data = { read: ok, favorites: ok, login: ok };
  await act(async () => root?.render(<SitePage siteId="s1" />));
  expect(button('Sign in again')).toBeDefined();
  expect(button('Change')).toBeUndefined();
});

it('separates provider support from missing account credentials even for a manually added host', async () => {
  const page = await render();
  const cells = page.querySelectorAll('table td');
  expect(cells[0].textContent).toContain('Favorites');
  expect(cells[0].textContent).toContain('Match source links');
  expect(cells[1].textContent).toBe('Voting · Pools');
});

it('shows no missing features for a fully supported preset', async () => {
  m.sites = [{ ...rule34, engine: 'e621', presetKey: 'E926', baseUrl: 'https://e926.net' }];
  const page = await render();
  const cells = page.querySelectorAll('table td');
  expect(cells[0].textContent?.split(' · ')).toHaveLength(10);
  expect(cells[1].textContent).toBe('None');
});

it('does not advertise a different engine on a known host', async () => {
  m.sites = [{ ...rule34, engine: 'e621' }];
  expect((await render()).querySelector('table')).toBeNull();
});

it('does not promise preset support for a custom site using the same engine', async () => {
  m.sites = [{ ...rule34, baseUrl: 'https://example.org' }];
  expect((await render()).querySelector('table')).toBeNull();
});
