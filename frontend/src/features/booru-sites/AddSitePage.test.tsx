// @vitest-environment happy-dom

import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { AddSitePicker, AddSiteStep, presetsToOffer, siteOffers } from './AddSitePage';

import type { BooruDetectionResult, BooruEngineCatalog, BooruSite } from '@/api';

const engine = (type: string, extra: object = {}) => ({
  type,
  credentialSchema: 'username+apikey',
  defaultCapabilities: { favorites: true, vote: false },
  supportedExploreSorts: ['new'],
  supportsExploreTagSearch: true,
  supportsSessionCookie: false,
  supportsRelations: false,
  supportsPools: false,
  ...extra
});
const catalog = {
  engines: [
    engine('e621'),
    engine('gelbooru', { credentialSchema: 'userid+apikey', supportsSessionCookie: true }),
    engine('furaffinity', { credentialSchema: 'username+session-cookie' }),
    engine('moebooru', { defaultCapabilities: { favorites: false, vote: false } })
  ],
  presets: [{ key: 'E621' }, { key: 'E926' }, { key: 'RULE34' }, { key: 'FURAFFINITY' }]
} as unknown as BooruEngineCatalog;

const m = vi.hoisted(() => ({
  sites: [] as unknown[],
  create: vi.fn(async (payload: { name: string; engine: string }) => ({ id: 'new', ...payload })),
  detect: vi.fn(async (): Promise<unknown> => ({ error: 'unknown', tried: [], attempts: [] })),
  navigate: vi.fn(async () => undefined),
  signIn: vi.fn(async () => true),
  canSignIn: false
}));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ children }: { children: ReactNode }) => <a href="/app/settings/accounts/add">{children}</a>,
  useNavigate: () => m.navigate
}));
vi.mock('@/hooks/booru-sites', () => ({
  useBooruSites: () => ({ data: m.sites }),
  useBooruEngineCatalog: () => ({ data: catalog }),
  useCreateBooruSite: () => ({ mutateAsync: m.create, isPending: false }),
  useDetectBooruEngine: () => ({ mutateAsync: m.detect })
}));
vi.mock('./useSiteActions', () => ({
  useSiteActions: () => ({ signIn: m.signIn, signingInId: null, error: null }),
  useSiteFeatures: () => ({ signIn: m.canSignIn })
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

beforeEach(() => {
  vi.clearAllMocks();
  m.sites = [];
  m.canSignIn = false;
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  vi.useRealTimers();
});

const render = async (node: ReactNode) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root?.render(node));
  return container;
};
const button = (text: string) => [...document.querySelectorAll('button')].find((b) => b.textContent?.includes(text))!;
const type = (id: string, value: string) =>
  act(async () => {
    const input = document.getElementById(id) as HTMLInputElement | HTMLSelectElement;
    const proto = input instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value')!.set!.call(input, value);
    input.dispatchEvent(new Event(input instanceof HTMLSelectElement ? 'change' : 'input', { bubbles: true }));
  });

const openOtherSite = () => render(<AddSitePicker />);
const submit = () => document.querySelector<HTMLButtonElement>('button[type="submit"]')!;

it('offers only the suggested sites not added yet, by key or by address', () => {
  const sites = [
    { presetKey: 'E621', baseUrl: 'https://e621.net' },
    { presetKey: null, baseUrl: 'https://api.rule34.xxx/' }
  ] as BooruSite[];
  expect(presetsToOffer(sites, catalog).map((preset) => preset.key)).toEqual(['E926', 'FURAFFINITY']);
  expect(presetsToOffer([], undefined)).toEqual([]);
});

it('says what a site gives and which credentials its favorites need', () => {
  const text = (type: string, canSignIn = false) =>
    siteOffers(catalog.engines.find((entry) => entry.type === type), 'Site', canSignIn).map((line) => line.text);
  expect(text('e621')).toEqual(['Browse in Explore · Favorites · Tag search', 'Favorites need your Username and API key']);
  expect(text('gelbooru')).toEqual([
    'Browse in Explore · Favorites · Tag search',
    'Favorites need your User ID and API key',
    'Adding and removing favorites also needs a sign-in'
  ]);
  expect(text('furaffinity', true)[1]).toBe('Favorites after you sign in to Site');
  expect(text('furaffinity')[1]).toBe('Favorites need cookies a and b from your browser');
  expect(text('moebooru')).toEqual(['Browse in Explore · Tag search']);
});

it('opens the step of the site picked, under a field for any other address', async () => {
  await render(<AddSitePicker />);
  expect(document.getElementById('add-site-address')).not.toBeNull();
  expect(document.getElementById('add-site-name')).toBeNull();
  await act(async () => button('e926').click());
  expect(m.navigate).toHaveBeenCalledWith({ to: '/app/settings/accounts/add/$choice', params: { choice: 'e926' } });
});

it('adds a suggested site with no credentials and opens its page', async () => {
  await render(<AddSiteStep choice="e621" />);
  await act(async () => button('Add e621').click());
  expect(m.create).toHaveBeenCalledWith({ name: 'e621', engine: 'e621', baseUrl: 'https://e621.net', enabled: true });
  expect(m.signIn).not.toHaveBeenCalled();
  expect(m.navigate).toHaveBeenCalledWith({ to: '/app/settings/accounts/$siteId', params: { siteId: 'new' } });
});

it('signs in to FurAffinity right after adding it where the app can', async () => {
  m.canSignIn = true;
  await render(<AddSiteStep choice="furaffinity" />);
  await act(async () => button('Add and sign in to FurAffinity').click());
  expect(m.signIn).toHaveBeenCalledWith(expect.objectContaining({ id: 'new', engine: 'furaffinity' }));
  expect(m.navigate).toHaveBeenCalledOnce();
});

it('shows why adding failed and stays on the step', async () => {
  m.create.mockRejectedValueOnce(new Error('A site with this address already exists.'));
  const page = await render(<AddSiteStep choice="e621" />);
  await act(async () => button('Add e621').click());
  expect(page.textContent).toContain('A site with this address already exists.');
  expect(m.navigate).not.toHaveBeenCalled();
});

it('names a step it does not know', async () => {
  const page = await render(<AddSiteStep choice="nowhere" />);
  expect(page.textContent).toContain('This site is not offered.');
});

it('adds any address once its engine is found, named after its host', async () => {
  vi.useFakeTimers();
  m.detect.mockResolvedValueOnce({ engine: 'moebooru', confidence: 'probe' } as BooruDetectionResult);
  await openOtherSite();
  expect(submit().disabled).toBe(true);
  await type('add-site-address', 'yande.re');
  // The detection waits for typing to pause: the delay is the contract.
  await act(async () => vi.advanceTimersByTimeAsync(700));
  expect(m.detect).toHaveBeenCalledWith('https://yande.re');
  expect(document.body.textContent).toContain('Moebooru');
  await act(async () => submit().click());
  expect(m.create).toHaveBeenCalledWith({ name: 'yande.re', engine: 'moebooru', baseUrl: 'https://yande.re', enabled: true });
});

it('lets the person pick the engine of a site GoonCave does not recognize', async () => {
  vi.useFakeTimers();
  await openOtherSite();
  await type('add-site-address', 'https://booru.example.org');
  await act(async () => vi.advanceTimersByTimeAsync(700));
  expect(submit().disabled).toBe(true);
  await type('add-site-engine', 'e621');
  await act(async () => submit().click());
  expect(m.create).toHaveBeenCalledWith({ name: 'booru.example.org', engine: 'e621', baseUrl: 'https://booru.example.org', enabled: true });
});

it('asks again for the engine of another address', async () => {
  vi.useFakeTimers();
  await openOtherSite();
  await type('add-site-address', 'https://booru.example.org');
  await act(async () => vi.advanceTimersByTimeAsync(700));
  await type('add-site-engine', 'e621');
  await type('add-site-address', 'https://other.example.org');
  await act(async () => vi.advanceTimersByTimeAsync(700));
  expect(document.querySelector<HTMLSelectElement>('#add-site-engine')!.value).toBe('');
  expect(submit().disabled).toBe(true);
});

it('says when the address does not answer', async () => {
  vi.useFakeTimers();
  m.detect.mockResolvedValueOnce({ error: 'unreachable', message: 'Connection refused.', attempts: [] });
  await openOtherSite();
  await type('add-site-address', 'down.example');
  await act(async () => vi.advanceTimersByTimeAsync(700));
  expect(document.body.textContent).toContain('The site did not answer. Connection refused.');
  expect(document.getElementById('add-site-engine')).toBeNull();
});
