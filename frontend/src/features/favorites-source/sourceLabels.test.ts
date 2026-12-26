import { describe, expect, it } from 'vitest';

import { canTargetSource, mapSourcesWithSiteNames } from './sourceLabels';

import type { BooruSite, SourceEntry } from '@/api';

describe('mapSourcesWithSiteNames', () => {
  it('excludes WD14 from selectable sources while retaining origin sites', () => {
    const sources: SourceEntry[] = [
      { key: 'danbooru', label: 'Danbooru' },
      { key: 'WD14', label: 'WD14' },
      { key: ' wd14 ', label: 'WD14' },
      { key: 'e621', label: 'e621' }
    ];

    expect(mapSourcesWithSiteNames(sources, [])).toEqual([sources[0], sources[3]]);
    expect(mapSourcesWithSiteNames([sources[1]], [])).toEqual([]);
  });

  it('uses site name for custom UUID source keys', () => {
    const siteId = 'ac642e46-fec5-442d-880d-f2216deb8c03';
    const sources: SourceEntry[] = [{ key: siteId, label: siteId }];
    const booruSites: BooruSite[] = [
      {
        id: siteId,
        name: 'rule34.xxx',
        engine: 'gelbooru',
        baseUrl: 'https://rule34.xxx',
        username: null,
        hasApiKey: false,
        hasSessionCookie: false,
        engineSupportsSessionCookie: false,
        browserSignIn: null,
        access: { read: { state: 'unchecked', message: null }, favorites: null, login: null },
        isPreset: false,
        presetKey: null,
        enabled: true,
        siteAutoSyncMidnight: false,
        siteReverseSyncEnabled: false,
        siteAutoFavEnabled: false,
        sortOrder: 1,
        createdAt: '2026-01-01T00:00:00.000Z',
        updatedAt: '2026-01-01T00:00:00.000Z',
        engineCredentialSchema: 'none'
      }
    ];

    const mapped = mapSourcesWithSiteNames(sources, booruSites);
    expect(mapped[0]).toMatchObject({ label: 'rule34.xxx', url: 'https://rule34.xxx' });
    const preset = { ...booruSites[0], presetKey: 'RULE34' };
    expect(mapSourcesWithSiteNames([{ key: 'rule34', label: 'Rule34' }], [preset])[0]?.url).toBe(preset.baseUrl);
  });

  it('falls back to original label when the custom site no longer exists', () => {
    const siteId = 'ac642e46-fec5-442d-880d-f2216deb8c03';
    const sources: SourceEntry[] = [{ key: siteId, label: siteId }];

    const mapped = mapSourcesWithSiteNames(sources, []);
    expect(mapped[0]?.label).toBe(siteId);
  });

  it('keeps preset providers unchanged', () => {
    const sources: SourceEntry[] = [
      { key: 'danbooru', label: 'danbooru' }
    ];

    const mapped = mapSourcesWithSiteNames(sources, []);
    expect(mapped[0]?.label).toBe('danbooru');
  });
});

it('keeps local tag sources out of remote source searches', () => {
  expect(['wd14', 'WD14', 'manual', ' MANUAL '].map(canTargetSource)).toEqual([false, false, false, false]);
  expect(['e621', 'danbooru', 'ac642e46-fec5-442d-880d-f2216deb8c03'].map(canTargetSource)).toEqual([true, true, true]);
});
