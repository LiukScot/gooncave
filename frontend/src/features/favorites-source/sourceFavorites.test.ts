import { describe, expect, it, vi } from 'vitest';

import {
  canonicalizeSourceKey,
  credentialPayload,
  favoritesErrorsOf,
  favoritesProgressOf,
  isCredentialReady,
  progressSegments,
  toggledKeys,
  tracked
} from './sourceFavorites';

import type { CredentialSummary, FavoriteSyncStatus } from '@/api';

describe('canonicalizeSourceKey', () => {
  it('gives every host of a source its one key', () => {
    expect(canonicalizeSourceKey(' Static2.E621.net ')).toBe('e621');
    expect(canonicalizeSourceKey('img.e621.net')).toBe('e621');
    expect(canonicalizeSourceKey('www.danbooru.donmai.us')).toBe('danbooru');
    expect(canonicalizeSourceKey('Pixiv')).toBe('pixiv');
  });
});

it('wants a username beside the key except for SauceNAO', () => {
  const keyOnly = { hasApiKey: true, username: null } as unknown as CredentialSummary;
  expect(isCredentialReady('SAUCENAO', keyOnly)).toBe(true);
  expect(isCredentialReady('E621', keyOnly)).toBe(false);
  expect(isCredentialReady('E621', { ...keyOnly, username: 'ann' })).toBe(true);
  expect(isCredentialReady('E621', undefined)).toBe(false);
});

it('turns a source on or off in a list of keys', () => {
  expect(toggledKeys(['e621.net', 'pixiv'], 'www.e621.net')).toEqual(['pixiv']);
  expect(toggledKeys(['pixiv'], 'Danbooru.donmai.us')).toEqual(['pixiv', 'danbooru']);
});

it('splits the bar between matched, failed and pending', () => {
  expect(progressSegments({ total: 4, matched: 1, failed: 1, pending: 2, queued: 1 })).toEqual({ matched: 25, failed: 25, pending: 50 });
  expect(progressSegments({ total: 0, matched: 0, failed: 0, pending: 0, queued: 0 })).toEqual({ matched: 0, failed: 0, pending: 0 });
});

describe('favorites sync status', () => {
  const status = (providers: { total: number; processed: number }[], results: { siteName: string; errors: string[] }[] = []) =>
    ({ progress: { providers }, results }) as unknown as FavoriteSyncStatus;

  it('names each error by its site', () => {
    expect(favoritesErrorsOf(status([], [{ siteName: 'e621', errors: ['denied', 'slow'] }]))).toEqual(['e621: denied', 'e621: slow']);
    expect(favoritesErrorsOf(null)).toEqual([]);
  });

  it('counts a site past its total as done, never past 100', () => {
    expect(favoritesProgressOf(status([{ total: 10, processed: 15 }, { total: 10, processed: 5 }]))).toBe(75);
    expect(favoritesProgressOf(status([{ total: 0, processed: 3 }]))).toBeNull();
    expect(favoritesProgressOf(null)).toBeNull();
  });
});

it('sends only what was typed, and no username for SauceNAO', () => {
  expect(credentialPayload('E621', { username: ' ann ', apiKey: ' key ' })).toEqual({ provider: 'E621', username: 'ann', apiKey: 'key' });
  expect(credentialPayload('E621', { username: 'ann', apiKey: '' })).toEqual({ provider: 'E621', username: 'ann' });
  expect(credentialPayload('SAUCENAO', { username: 'ann', apiKey: '' })).toBeNull();
  expect(credentialPayload('E621', { username: ' ', apiKey: ' ' })).toBeNull();
});

it('shows a request loading, then empty or holding its error', async () => {
  const states: unknown[] = [];
  await tracked((state) => states.push(state), async () => {});
  await tracked((state) => states.push(state), vi.fn().mockRejectedValue(new Error('offline')));
  expect(states).toEqual([
    { loading: true, error: null },
    { loading: false, error: null },
    { loading: true, error: null },
    { loading: false, error: 'offline' }
  ]);
});
