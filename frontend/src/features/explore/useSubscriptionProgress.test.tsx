// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  PROGRESS_CHECK_MS,
  syncProgressText,
  useSubscriptionProgress,
  type SubscriptionProgress
} from './useSubscriptionProgress';

import { api } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let shown: SubscriptionProgress | null | undefined;
function Probe({ active }: { active: boolean }) {
  shown = useSubscriptionProgress(active);
  return null;
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe('useSubscriptionProgress', () => {
  it('follows the running sync while the feed waits, and stops asking once it shows', async () => {
    vi.useFakeTimers();
    const ask = vi
      .spyOn(api, 'subscriptionProgress')
      .mockResolvedValueOnce({ read: null, total: null, sites: null })
      .mockResolvedValue({ read: 40, total: 359, sites: ['e621'] });
    const root = createRoot(document.createElement('div'));
    await act(async () => root.render(<Probe active />));
    expect(shown).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(PROGRESS_CHECK_MS);
    });
    expect(shown).toEqual({ read: 40, total: 359, sites: ['e621'] });
    await act(async () => root.render(<Probe active={false} />));
    expect(shown).toBeNull();
    const asked = ask.mock.calls.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(PROGRESS_CHECK_MS * 4);
    });
    expect(ask).toHaveBeenCalledTimes(asked);
    act(() => root.unmount());
  });

  it('names the sites it waits for and counts only more than one search', () => {
    expect(syncProgressText({ read: 0, total: 1, sites: ['FurAffinity'] })).toEqual({
      label: 'Loading FurAffinity posts…',
      count: null
    });
    expect(syncProgressText({ read: 3, total: 10, sites: ['e621', 'Danbooru', 'FurAffinity'] })).toEqual({
      label: 'Loading e621, Danbooru, and FurAffinity posts…',
      count: '3 of 10'
    });
    expect(syncProgressText({ read: 0, total: 2, sites: [] }).label).toBe('Reading your searches…');
    // A feed page reading older posts counts no searches.
    expect(syncProgressText({ read: 0, total: 0, sites: ['e621', 'Rule34'] })).toEqual({
      label: 'Looking for older e621 and Rule34 posts…',
      count: null
    });
  });
});
