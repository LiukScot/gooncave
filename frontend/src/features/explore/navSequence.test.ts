import { describe, expect, it } from 'vitest';

import { anchorIndexOf, firstLoadedHead, relativeStep, sequenceKeys } from './navSequence';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';

const results = ['s:1', 's:2', 's:3', 's:4'];

describe('anchorIndexOf', () => {
  it('follows the open post while the reader moves along the sequence', () => {
    expect(anchorIndexOf(results, 's:2', 's:2')).toBe(1);
  });

  it('holds the anchor when the open post is in the sequence too', () => {
    // The case a comic makes ordinary: its pages are results in their own
    // right, so a page opened from the pool navigator is findable here. The
    // reader is still standing at s:2, and the next step is s:3.
    expect(anchorIndexOf(results, 's:4', 's:2')).toBe(1);
  });

  it('holds the anchor when the open post is outside the sequence', () => {
    expect(anchorIndexOf(results, 's:99', 's:2')).toBe(1);
  });

  it('falls back to the open post when nothing is anchored yet', () => {
    expect(anchorIndexOf(results, 's:3', null)).toBe(2);
  });

  it('falls back when the anchor is no longer in the sequence', () => {
    expect(anchorIndexOf(results, 's:3', 's:99')).toBe(2);
  });

  it('reports nothing to step from when neither is in the sequence', () => {
    expect(anchorIndexOf(results, 's:99', 's:98')).toBe(-1);
    expect(anchorIndexOf(results, null, null)).toBe(-1);
  });
});

describe('relativeStep', () => {
  it('loads another results page when Next reaches the loaded edge', () => {
    expect(relativeStep(39, 1, 40, true)).toBe('load-next');
  });

  it('returns a loaded neighbour without fetching', () => {
    expect(relativeStep(20, 1, 40, true)).toBe(21);
    expect(relativeStep(20, -1, 40, true)).toBe(19);
  });

  it('stops at the real end of the sequence', () => {
    expect(relativeStep(39, 1, 40, false)).toBeNull();
    expect(relativeStep(0, -1, 40, true)).toBeNull();
  });
});

const p = (siteId: string, remoteId: string) => ({ siteId, remoteId }) as ExplorePost;

describe('sequenceKeys', () => {
  it('steps a pool page by page, whatever the results hold', () => {
    const keys = sequenceKeys({ siteId: 'e', postIds: ['1', '2'] }, [[p('s', '9')]]);
    expect(keys.navKeys).toEqual(['e:1', 'e:2']);
    expect(keys.groupKeyOf.size).toBe(0);
  });

  it('steps the results from group to group, passing over Gallery files', () => {
    const keys = sequenceKeys(null, [[p('s', '1'), p('t', '7')], [p(LIBRARY_SITE_ID, 'f')], [p('s', '2')]]);
    expect(keys.navKeys).toEqual(['s:1', 's:2']);
    expect(keys.groupKeyOf.get('t:7')).toBe('s:1');
    expect(keys.groupKeyOf.get(`${LIBRARY_SITE_ID}:f`)).toBe(`${LIBRARY_SITE_ID}:f`);
  });
});

describe('firstLoadedHead', () => {
  it('lands on the first new group in grid order, not on a copy or a Gallery file', () => {
    const loaded = [p(LIBRARY_SITE_ID, 'f'), p('t', '7'), p('s', '3')];
    const stacks = [[p('s', '1'), p('t', '7')], [p(LIBRARY_SITE_ID, 'f')], [p('s', '3')]];
    expect(firstLoadedHead(stacks, loaded)).toBe(stacks[2][0]);
    expect(firstLoadedHead(stacks, [])).toBeUndefined();
  });
});
