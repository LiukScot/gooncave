import { describe, expect, it } from 'vitest';

import { detailBack, detailNavControls } from './detailBack';

describe('detailBack', () => {
  it('returns to the pool before anything else', () => {
    expect(detailBack({ inPool: true, excursion: { returnsByBack: true }, entryPushed: true }))
      .toEqual({ to: 'pool' });
  });

  it('returns from an excursion to where it started, by history only when that is the entry before', () => {
    expect(detailBack({ inPool: false, excursion: { returnsByBack: true }, entryPushed: true }))
      .toEqual({ to: 'excursion', byHistory: true });
    expect(detailBack({ inPool: false, excursion: {}, entryPushed: true }))
      .toEqual({ to: 'excursion', byHistory: false });
  });

  it('goes back one entry to the results only when opening the post pushed one', () => {
    expect(detailBack({ inPool: false, excursion: null, entryPushed: true })).toEqual({ to: 'pushed' });
    expect(detailBack({ inPool: false, excursion: null, entryPushed: false })).toEqual({ to: 'grid' });
  });
});

describe('detailNavControls', () => {
  const goRelative = () => {};
  const base = { excursion: null, goRelative, anchorIndex: 1, count: 3, hasMore: false, sort: 'new' as const, inPool: false };

  it('steps through the results around the open post', () => {
    expect(detailNavControls(base)).toEqual({ goRelative, hasPrev: true, hasNext: true, backLabel: 'Back to explore' });
    expect(detailNavControls({ ...base, anchorIndex: 0 }).hasPrev).toBe(false);
  });

  it('keeps Next at the last post only while more can load', () => {
    expect(detailNavControls({ ...base, anchorIndex: 2 }).hasNext).toBe(false);
    expect(detailNavControls({ ...base, anchorIndex: 2, hasMore: true }).hasNext).toBe(true);
  });

  it('offers neither step for a post the results do not hold', () => {
    expect(detailNavControls({ ...base, anchorIndex: -1, hasMore: true })).toMatchObject({ hasPrev: false, hasNext: false });
  });

  it('takes every control from an excursion', () => {
    const excursion = { goRelative: () => {}, hasPrev: false, hasNext: false, backLabel: 'Back to gallery' };
    expect(detailNavControls({ ...base, excursion, inPool: true })).toEqual(excursion);
  });
});
