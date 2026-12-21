// @vitest-environment happy-dom

import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { BooruSitesPanel } from './BooruSitesPanel';

const m = vi.hoisted(() => ({ sites: [] as { id: string; name: string }[] }));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, to }: { children: ReactNode; to: string }) => <a href={to}>{children}</a>
}));
vi.mock('@/hooks/booru-sites', () => ({ useBooruSites: () => ({ data: m.sites, isLoading: false, error: null }) }));
vi.mock('@/features/booru-sites/ConfiguredSiteCard', () => ({
  ConfiguredSiteCard: ({ site }: { site: { name: string } }) => <span className="row">{site.name}</span>
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  m.sites = [];
});

const render = () => {
  const container = document.createElement('div');
  root = createRoot(container);
  act(() => root?.render(<BooruSitesPanel />));
  return container;
};

it('says what a site is for when there is none, and leads to Add a site', () => {
  const page = render();
  expect(page.textContent).toContain('Add a site to browse it in Explore and sync your favorites.');
  expect(page.querySelector('a')?.getAttribute('href')).toBe('/app/settings/accounts/add');
});

it('lists the sites in the order the core gives them, without move controls', () => {
  m.sites = [
    { id: 'b', name: 'Danbooru' },
    { id: 'a', name: 'e621' }
  ];
  const page = render();
  expect([...page.querySelectorAll('.row')].map((row) => row.textContent)).toEqual(['Danbooru', 'e621']);
  expect(page.querySelector('[aria-label^="Move"]')).toBeNull();
});
