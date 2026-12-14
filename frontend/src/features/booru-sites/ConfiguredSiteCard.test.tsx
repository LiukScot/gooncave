// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { ConfiguredSiteCard } from './ConfiguredSiteCard';

import { api, type BooruSite, type SiteAccess } from '@/api';

vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, params }: { children: ReactNode; params: { siteId: string } }) => (
    <a href={`/app/settings/accounts/${params.siteId}`}>{children}</a>
  )
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let queryClient = new QueryClient();

afterEach(() => {
  vi.restoreAllMocks();
  queryClient = new QueryClient();
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const site = {
  id: 's1',
  name: 'Rule34',
  engine: 'gelbooru',
  baseUrl: 'https://api.rule34.xxx',
  enabled: true,
  access: {
    read: { state: 'unchecked', message: null },
    favorites: { state: 'missing', message: 'Add your API key.' },
    login: { state: 'unchecked', message: null }
  }
} as BooruSite;

const render = (shown: BooruSite = site) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const show = (next: BooruSite) =>
    act(() => root?.render(<QueryClientProvider client={queryClient}><ConfiguredSiteCard site={next} /></QueryClientProvider>));
  show(shown);
  return { text: () => container.textContent ?? '', show };
};

const answered = { read: { state: 'ok', message: null }, favorites: null, login: null } as SiteAccess;

it('opens the site page and shows each state in words, not only in colour', () => {
  vi.spyOn(api, 'testBooruSite').mockReturnValue(new Promise(() => undefined));
  const { text } = render();
  expect(document.querySelector('a')?.getAttribute('href')).toBe('/app/settings/accounts/s1');
  expect(text()).toContain('Read: not checked');
  expect(text()).toContain('Favorites: needs setup');
  expect(text()).toContain('Login: not checked');
  expect(text()).toContain('Add your API key.');
});

it('shows what the site last answered, as the core keeps it', () => {
  vi.spyOn(api, 'testBooruSite');
  const { text } = render({
    ...site,
    access: {
      read: { state: 'missing', message: 'The site needs your User ID and API key to search.' },
      favorites: { state: 'missing', message: 'Add your API key.' },
      login: { state: 'ok', message: null }
    }
  });
  expect(text()).toContain('Read: needs setup');
  expect(text()).toContain('Login: works');
  expect(text()).toContain('The site needs your User ID and API key to search.');
  expect(api.testBooruSite).not.toHaveBeenCalled();
});

it('asks a site with no answer once while the app runs, and says it is checking', async () => {
  let answer: (access: SiteAccess) => void = () => undefined;
  vi.spyOn(api, 'testBooruSite').mockReturnValue(new Promise((resolve) => (answer = resolve)));
  const { text, show } = render();
  expect(api.testBooruSite).toHaveBeenCalledWith('s1');
  await vi.waitFor(() => expect(text()).toContain('Checking…'));
  await act(async () => answer(answered));
  await vi.waitFor(() => expect(text()).not.toContain('Checking…'));
  // The site could not be reached, so the list still has no answer: it is not asked again.
  show({ ...site });
  expect(api.testBooruSite).toHaveBeenCalledOnce();
});
