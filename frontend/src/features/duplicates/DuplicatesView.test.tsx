// @vitest-environment happy-dom

import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { DuplicatesView, type DuplicatesViewProps } from './DuplicatesView';

vi.mock('@tanstack/react-router', () => ({
  Link: ({ to, children }: { to: string; children: ReactNode }) => <a href={to}>{children}</a>
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

const props = (overrides: Partial<DuplicatesViewProps> = {}): DuplicatesViewProps => ({
  loading: false,
  error: null,
  providers: [
    { key: 'E621', label: 'e621', url: 'https://e621.net' },
    { key: 'DANBOORU', label: 'Danbooru', url: 'https://danbooru.donmai.us' }
  ],
  choice: 'off',
  chosenSites: [],
  sitesUnsaved: false,
  saving: false,
  running: false,
  runError: null,
  choose: vi.fn(),
  toggleSite: vi.fn(),
  saveSites: vi.fn(),
  retry: vi.fn(),
  retryPending: false,
  ...overrides
});

const render = (viewProps: DuplicatesViewProps) => {
  const container = document.createElement('div');
  root = createRoot(container);
  act(() => root?.render(<DuplicatesView {...viewProps} />));
  return container;
};

const button = (container: HTMLElement, text: string) =>
  [...container.querySelectorAll('button')].find((item) => item.textContent === text);

it('offers doing nothing and the two policies as one choice', () => {
  const choose = vi.fn();
  const container = render(props({ choice: 'favorite_all', choose }));
  const radios = [...container.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
  expect(radios.map((radio) => radio.value)).toEqual(['off', 'favorite_all', 'preferred_only']);
  expect(radios.map((radio) => radio.checked)).toEqual([false, true, false]);
  expect(container.textContent).toContain('Do nothing');

  act(() => radios[2]?.click());
  expect(choose).toHaveBeenCalledWith('preferred_only');
});

it('shows the sites only for chosen sites, and keeps them only once one is chosen', () => {
  expect(render(props({ choice: 'favorite_all' })).querySelector('[aria-label="Sites where favorites stay"]')).toBeNull();
  act(() => root?.unmount());

  const toggleSite = vi.fn();
  const empty = render(props({ choice: 'preferred_only', sitesUnsaved: true, toggleSite }));
  const sites = [...empty.querySelectorAll<HTMLButtonElement>('[aria-label="Sites where favorites stay"] button')];
  expect(sites.map((site) => site.textContent)).toEqual(['e621', 'Danbooru']);
  expect(sites.map((site) => site.querySelector('img')?.getAttribute('src'))).toEqual(['/site-logos/e621.svg', '/site-logos/danbooru.svg']);
  expect(empty.textContent).toContain('Choose at least one site.');
  expect(button(empty, 'Keep these sites')).toBeUndefined();
  act(() => sites[1]?.click());
  expect(toggleSite).toHaveBeenCalledWith('DANBOORU');
  act(() => root?.unmount());

  const saveSites = vi.fn();
  const chosen = render(props({ choice: 'preferred_only', chosenSites: ['E621'], sitesUnsaved: true, saveSites }));
  expect(chosen.querySelector('[aria-pressed="true"]')?.textContent).toBe('e621');
  act(() => button(chosen, 'Keep these sites')?.click());
  expect(saveSites).toHaveBeenCalled();
  act(() => root?.unmount());

  expect(button(render(props({ choice: 'preferred_only', chosenSites: ['E621'] })), 'Keep these sites')).toBeUndefined();
});

it('offers to try a failed run again', () => {
  const retry = vi.fn();
  const container = render(props({ choice: 'favorite_all', runError: 'e621 did not answer', retry }));
  expect(container.querySelector('[role="alert"]')?.textContent).toContain('e621 did not answer');
  act(() => button(container, 'Try again')?.click());
  expect(retry).toHaveBeenCalled();
});

it('points to adding a site when there is none to choose', () => {
  const container = render(props({ choice: 'preferred_only', providers: [], sitesUnsaved: true }));
  expect(container.querySelector('a')?.getAttribute('href')).toBe('/app/settings/accounts');
  expect(container.textContent).not.toContain('Choose at least one site.');
});
