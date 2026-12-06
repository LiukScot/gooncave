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

const progress = (read: number, total: number, sites: string[]) => ({
  read,
  total,
  sites,
  slowSites: [],
  slowConnection: false
});

describe('useSubscriptionProgress', () => {
  it('follows the running sync while the feed waits, and stops asking once it shows', async () => {
    vi.useFakeTimers();
    const ask = vi
      .spyOn(api, 'subscriptionProgress')
      .mockResolvedValueOnce({ read: null, total: null, sites: null, slowSites: [], slowConnection: false })
      .mockResolvedValue({ read: 40, total: 359, sites: ['e621'], slowSites: ['e621'], slowConnection: false });
    const root = createRoot(document.createElement('div'));
    await act(async () => root.render(<Probe active />));
    expect(shown).toBeNull();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(PROGRESS_CHECK_MS);
    });
    expect(shown).toEqual({ read: 40, total: 359, sites: ['e621'], slowSites: ['e621'], slowConnection: false });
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
    expect(syncProgressText(progress(0, 1, ['FurAffinity']))).toEqual({
      label: 'Loading FurAffinity posts…',
      count: null,
      slow: null
    });
    expect(syncProgressText(progress(3, 10, ['e621', 'Danbooru', 'FurAffinity']))).toMatchObject({
      label: 'Loading e621, Danbooru, and FurAffinity posts…',
      count: '3 of 10'
    });
    expect(syncProgressText(progress(0, 2, [])).label).toBe('Reading your searches…');
    // A feed page reading older posts counts no searches.
    expect(syncProgressText(progress(0, 0, ['e621', 'Rule34']))).toMatchObject({
      label: 'Looking for older e621 and Rule34 posts…',
      count: null
    });
  });

  it('says whether the connection or some sites are slower than usual', () => {
    const sites = ['e621', 'Rule34'];
    expect(syncProgressText({ ...progress(1, 9, sites), slowSites: ['e621'] }).slow).toBe(
      'e621 is answering slower than usual.'
    );
    expect(syncProgressText({ ...progress(1, 9, sites), slowSites: sites }).slow).toBe(
      'e621 and Rule34 are answering slower than usual.'
    );
    expect(syncProgressText({ ...progress(1, 9, sites), slowSites: sites, slowConnection: true }).slow).toBe(
      'Your connection is slower than usual.'
    );
  });
});
