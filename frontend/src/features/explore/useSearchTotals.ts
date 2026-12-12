import { useEffect, useState } from 'react';

import { api, type ExploreSort, type ExploreWindow } from '@/api';

/**
 * How many posts the Explore search finds on each of its sites, asked beside the first page so
 * it never delays it. `null` while the answer is on its way and on the History and Subscriptions
 * feeds, which have no search total.
 */
export function useSearchTotals({
  sort,
  tagQuery,
  popularWindow,
  popularDate,
  activeSiteIds,
  sitesReady
}: {
  sort: ExploreSort;
  tagQuery: string;
  popularWindow: ExploreWindow;
  popularDate: string;
  activeSiteIds: string[];
  sitesReady: boolean;
}): Record<string, number | null> | null {
  const [totals, setTotals] = useState<Record<string, number | null> | null>(null);
  const searches = sort !== 'subscribed' && sort !== 'history';
  // Joined so a new array with the same sites does not ask again.
  const siteKey = activeSiteIds.join(',');
  useEffect(() => {
    setTotals(null);
    if (!searches || !sitesReady) return;
    const controller = new AbortController();
    api
      .exploreTotals({
        tags: tagQuery.split(/[\s,]+/).filter(Boolean),
        sort,
        window: popularWindow,
        date: popularWindow === 'all' ? undefined : popularDate,
        siteIds: siteKey ? siteKey.split(',') : [],
        signal: controller.signal
      })
      .then(({ totals: found }) => {
        if (!controller.signal.aborted) setTotals(found);
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return;
        console.error('[developer] Cannot count the Explore search:', error);
        // No site total: the count falls back to the posts loaded.
        setTotals({});
      });
    return () => controller.abort();
  }, [searches, sitesReady, sort, tagQuery, popularWindow, popularDate, siteKey]);
  return totals;
}
