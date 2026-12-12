// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { useSearchTotals } from './useSearchTotals';

import { api, type ExploreSort } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let shown: Record<string, number | null> | null | undefined;
function Probe({ sort, tagQuery = 'canine', sitesReady = true }: { sort: ExploreSort; tagQuery?: string; sitesReady?: boolean }) {
  shown = useSearchTotals({
    sort,
    tagQuery,
    popularWindow: 'week',
    popularDate: '2026-10-13',
    activeSiteIds: ['gelbooru', 'e621'],
    sitesReady
  });
  return null;
}

afterEach(() => {
  vi.restoreAllMocks();
  shown = undefined;
});

describe('useSearchTotals', () => {
  it('asks the totals of the search on screen and clears them for a new search', async () => {
    const ask = vi
      .spyOn(api, 'exploreTotals')
      .mockResolvedValue({ totals: { gelbooru: 48_213, e621: null } });
    const root = createRoot(document.createElement('div'));
    await act(async () => root.render(<Probe sort="popular" />));
    expect(ask).toHaveBeenCalledWith(
      expect.objectContaining({
        tags: ['canine'],
        sort: 'popular',
        window: 'week',
        date: '2026-10-13',
        siteIds: ['gelbooru', 'e621']
      })
    );
    expect(shown).toEqual({ gelbooru: 48_213, e621: null });
    let answer: (value: { totals: Record<string, number | null> }) => void = () => undefined;
    ask.mockReturnValue(new Promise((resolve) => (answer = resolve)));
    await act(async () => root.render(<Probe sort="popular" tagQuery="feline" />));
    expect(shown).toBeNull();
    await act(async () => answer({ totals: { gelbooru: 7 } }));
    expect(shown).toEqual({ gelbooru: 7 });
    act(() => root.unmount());
  });

  it('asks nothing on the feeds or before the sites are known', async () => {
    const ask = vi.spyOn(api, 'exploreTotals').mockResolvedValue({ totals: {} });
    const root = createRoot(document.createElement('div'));
    await act(async () => root.render(<Probe sort="subscribed" />));
    await act(async () => root.render(<Probe sort="history" />));
    await act(async () => root.render(<Probe sort="new" sitesReady={false} />));
    expect(ask).not.toHaveBeenCalled();
    expect(shown).toBeNull();
    act(() => root.unmount());
  });

  it('logs a failed count and leaves the count to the posts loaded', async () => {
    vi.spyOn(api, 'exploreTotals').mockRejectedValue(new Error('offline'));
    const log = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const root = createRoot(document.createElement('div'));
    await act(async () => root.render(<Probe sort="new" />));
    expect(shown).toEqual({});
    expect(log).toHaveBeenCalledWith('[developer] Cannot count the Explore search:', expect.any(Error));
    act(() => root.unmount());
  });
});
