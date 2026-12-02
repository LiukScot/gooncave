// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { ConfiguredSiteCard, type ConfiguredSiteCardProps } from './ConfiguredSiteCard';

import type { BooruSite } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const site = {
  id: 's1',
  name: 'Site',
  engine: 'danbooru',
  baseUrl: 'https://example.test',
  enabled: true,
  isPreset: false,
  siteAutoSyncMidnight: true,
  siteReverseSyncEnabled: false,
  siteAutoFavEnabled: false
} as BooruSite;

const render = (overrides: Partial<ConfiguredSiteCardProps> = {}) => {
  const props: ConfiguredSiteCardProps = {
    site,
    schema: 'none',
    features: { favorites: true, automaticFavorites: true, autoFavorite: true, tagRefresh: true, signIn: false },
    test: undefined,
    testing: false,
    saving: false,
    signingIn: false,
    refresh: null,
    onMove: vi.fn(),
    onToggleEnabled: vi.fn(),
    onToggleSetting: vi.fn(),
    onSignIn: vi.fn(async () => undefined),
    onSave: vi.fn(async () => site),
    onTest: vi.fn(async () => undefined),
    onRefreshTags: vi.fn(),
    onStopRefresh: vi.fn(),
    onDelete: vi.fn(),
    ...overrides
  };
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(<ConfiguredSiteCard {...props} />));
  return props;
};

const input = (id: string) => document.getElementById(id) as HTMLInputElement;

it('switches each setting by its own key and disables the ones this build lacks', () => {
  const props = render({
    features: { favorites: true, automaticFavorites: false, autoFavorite: false, tagRefresh: true, signIn: false }
  });
  expect(input('s1-site-auto-sync-midnight').disabled).toBe(true);
  expect(input('s1-site-reverse-sync-enabled').disabled).toBe(false);
  expect(input('s1-site-auto-fav-enabled').disabled).toBe(true);
  expect(document.body.textContent).toContain('Daily automatic sync is not available');
  act(() => input('s1-site-reverse-sync-enabled').click());
  expect(props.onToggleSetting).toHaveBeenCalledWith('siteReverseSyncEnabled');
});

it('moves, tests and deletes a site without credentials from its own buttons', () => {
  const props = render({ test: [{ ok: false, label: 'Credentials: HTTP 401' }] });
  const button = (name: string) =>
    [...document.querySelectorAll('button')].find((b) => b.title === name || b.textContent === name)!;
  act(() => button('Move down').click());
  act(() => button('Test connection').click());
  act(() => button('Delete site').click());
  expect(props.onMove).toHaveBeenCalledWith(1);
  expect(props.onTest).toHaveBeenCalledTimes(1);
  expect(props.onDelete).toHaveBeenCalledTimes(1);
  expect(document.body.textContent).toContain('✗  Credentials: HTTP 401');
});

it('counts a running tag re-read and offers to stop it', () => {
  const props = render({
    refresh: { siteId: 's1', status: 'running', processed: 3, total: 10, updated: 2, failed: 1 } as ConfiguredSiteCardProps['refresh']
  });
  expect(document.body.textContent).toContain('Re-reading tags 3/10 · 2 updated · 1 failed');
  act(() => [...document.querySelectorAll('button')].find((b) => b.textContent === 'Stop')!.click());
  expect(props.onStopRefresh).toHaveBeenCalledTimes(1);
});
