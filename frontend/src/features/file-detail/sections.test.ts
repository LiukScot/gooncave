import { describe, expect, it } from 'vitest';

import {
  buildProviderHighlights,
  sourceKeyFromResult,
  buildTagGroups,
  buildTagSourceSummary,
  sortTagGroups,
  withImpliedTags
} from './sections';

import type { FileTag, ProviderRun } from '@/api';

const tag = (overrides: Partial<FileTag> & { tag: string }): FileTag => ({
  canonicalTag: overrides.tag,
  category: 'general',
  source: 'WD14',
  score: null,
  sourceUrl: null,
  ...overrides
});

const pills = (groups: ReturnType<typeof buildTagGroups>) =>
  groups.flatMap((group) =>
    group.tags.map((entry) => ({
      tag: entry.tag,
      originals: entry.originals,
      category: group.category
    }))
  );

it('shows the favorited site in Sources even when scans produced no tags', () => {
  expect(buildTagSourceSummary([], {}, ['Rule34'])).toBe('rule34');
  expect(buildTagSourceSummary([tag({ tag: 'fox', source: 'Rule34' })], {}, ['Rule34']))
    .toBe('rule34');
});

describe('buildTagGroups', () => {
  it('merges aliased tags into one pill carrying both originals', () => {
    const groups = buildTagGroups([
      tag({ tag: '1girls', canonicalTag: 'female' }),
      tag({ tag: 'female', canonicalTag: 'female' })
    ]);
    expect(pills(groups)).toEqual([
      { tag: 'female', originals: ['1girls', 'female'], category: 'general' }
    ]);
  });

  it('merges across categories rather than splitting the group', () => {
    // Two providers can file alias-equivalent tags differently. Splitting
    // would render two pills both reading `female`, and removing either
    // would take away only half the group.
    const groups = buildTagGroups([
      tag({ tag: '1girls', canonicalTag: 'female', category: 'general' }),
      tag({ tag: 'female', canonicalTag: 'female', category: 'species' })
    ]);
    const merged = pills(groups);
    expect(merged).toHaveLength(1);
    expect(merged[0].originals).toEqual(['1girls', 'female']);
    // The row spelling the canonical tag decides which section it lands in.
    expect(merged[0].category).toBe('species');
  });

  it('takes a site\'s category over another site\'s general for the same tag, in any order', () => {
    // rule34 files every tag as general; e621 names the species.
    const rows = [
      tag({ tag: 'slugcat', canonicalTag: 'slugcat', category: 'general', source: 'RULE34' }),
      tag({ tag: 'slugcat', canonicalTag: 'slugcat', category: 'species', source: 'E621' })
    ];
    for (const ordered of [rows, [...rows].reverse()]) {
      expect(pills(buildTagGroups(ordered))).toEqual([{ tag: 'slugcat', originals: ['slugcat'], category: 'species' }]);
    }
  });

  it('falls back to the first category by name when no row is canonical', () => {
    const groups = buildTagGroups([
      tag({ tag: 'zebra', canonicalTag: 'equine', category: 'species' }),
      tag({ tag: 'aardvark', canonicalTag: 'equine', category: 'artist' })
    ]);
    expect(pills(groups)[0].category).toBe('artist');
  });

  it('does not depend on the order the rows arrive in', () => {
    const rows = [
      tag({ tag: 'zebra', canonicalTag: 'equine', category: 'species' }),
      tag({ tag: 'aardvark', canonicalTag: 'equine', category: 'artist' })
    ];
    expect(pills(buildTagGroups(rows))).toEqual(
      pills(buildTagGroups([...rows].reverse()))
    );
  });

  it('shows a manual category over provider categories regardless of spelling or row order', () => {
    for (const manualTag of ['female', '1girls']) {
      const rows = [
        tag({ tag: 'female', canonicalTag: 'female', category: 'species', source: 'E621' }),
        tag({ tag: manualTag, canonicalTag: 'female', category: 'artist', source: 'MANUAL' })
      ];
      for (const ordered of [rows, [...rows].reverse()]) {
        expect(pills(buildTagGroups(ordered))[0].category).toBe('artist');
      }
    }
  });

  it('keeps unrelated tags apart', () => {
    const groups = buildTagGroups([
      tag({ tag: 'solo' }),
      tag({ tag: 'female' })
    ]);
    expect(pills(groups).map((pill) => pill.tag)).toEqual(['female', 'solo']);
  });

  it('takes the highest score across the merged rows', () => {
    const groups = buildTagGroups([
      tag({ tag: '1girls', canonicalTag: 'female', score: 0.4 }),
      tag({ tag: 'female', canonicalTag: 'female', score: 0.9 })
    ]);
    expect(groups[0].tags[0].score).toBe(0.9);
  });
});

describe('withImpliedTags', () => {
  const group = (category: string, ...names: string[]) => ({
    category,
    tags: names.map((tag) => ({
      tag,
      originals: [tag],
      category,
      sources: new Set(['WD14']),
      score: null
    }))
  });
  const names = (groups: readonly { tags: readonly { tag: string }[] }[]) =>
    groups.map((g) => g.tags.map((t) => t.tag));

  it('leaves the groups alone when nothing is implied', () => {
    const groups = [group('general', 'wolf')];
    expect(withImpliedTags(groups, [])).toBe(groups);
  });

  it('files implied tags in with the general ones, in order', () => {
    const result = withImpliedTags([group('general', 'wolf')], ['canid']);
    expect(names(result)).toEqual([['canid', 'wolf']]);
    expect(result[0].tags[0].implied).toBe(true);
    expect(result[0].tags[1].implied).toBeUndefined();
  });

  it('skips an implied tag the file already asserts', () => {
    const groups = [group('artist', 'someone'), group('general', 'canid')];
    expect(withImpliedTags(groups, ['canid'])).toBe(groups);
  });

  it('opens a general group when the file has none', () => {
    const result = withImpliedTags([group('artist', 'someone')], ['canid']);
    expect(result.map((g) => g.category)).toEqual(['artist', 'general']);
    expect(names(result)).toEqual([['someone'], ['canid']]);
  });
});

describe('sortTagGroups', () => {
  it('orders groups the same way whatever order they arrive in', () => {
    const arrived = ['zzz', 'meta', 'invalid', 'general', 'species', 'artist', 'character'];
    const sorted = sortTagGroups(
      arrived.map((category) => ({ category, tags: [] }))
    );
    expect(sorted.map((g) => g.category)).toEqual([
      'artist',
      'character',
      'species',
      'general',
      'meta',
      'invalid',
      'zzz'
    ]);
  });
});

describe('buildProviderHighlights', () => {
  const context = {
    displayFilterActive: false,
    displaySet: new Set<string>(),
    booruSiteNameById: {}
  };
  const run = (overrides: Partial<ProviderRun>): ProviderRun =>
    ({
      id: 'run',
      provider: 'SAUCENAO',
      status: 'COMPLETED',
      score: null,
      sourceUrl: null,
      results: [],
      ...overrides
    }) as ProviderRun;

  it('keeps the last good scan when a newer one of that provider failed', () => {
    const highlights = buildProviderHighlights(
      [
        run({ id: 'failed', status: 'FAILED' }),
        run({
          id: 'good',
          results: [{ sourceUrl: 'https://e621.net/posts/1', score: 95 }]
        } as Partial<ProviderRun>)
      ],
      context
    );
    expect(highlights.map((item) => item.sourceUrl)).toEqual([
      'https://e621.net/posts/1'
    ]);
  });

  it('reads the best match an older scan kept on the run itself', () => {
    const [only] = buildProviderHighlights(
      [run({ sourceUrl: 'https://e621.net/posts/2', score: 92, results: null } as unknown as Partial<ProviderRun>)],
      context
    );
    expect(only).toMatchObject({ sourceUrl: 'https://e621.net/posts/2', score: 92, distance: 8 });
  });

  it('leaves out matches without a link, under the threshold or outside the sources shown', () => {
    const results = [
      { sourceUrl: null, score: 99 },
      { sourceUrl: 'https://e621.net/posts/3', score: 89 },
      { sourceUrl: 'https://e621.net/posts/4', score: 95 },
      { sourceUrl: 'https://danbooru.donmai.us/posts/5', score: 95 }
    ];
    const shown = (filter: Set<string> | null) =>
      buildProviderHighlights([run({ results } as unknown as Partial<ProviderRun>)], {
        ...context,
        displayFilterActive: filter !== null,
        displaySet: filter ?? new Set()
      }).map((item) => item.sourceUrl);
    expect(shown(null)).toEqual(['https://e621.net/posts/4', 'https://danbooru.donmai.us/posts/5']);
    const e621 = sourceKeyFromResult('https://e621.net/posts/4', null) ?? '';
    expect(shown(new Set([e621]))).toEqual(['https://e621.net/posts/4']);
  });
});
