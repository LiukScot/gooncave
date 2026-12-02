import { useCallback, useState } from 'react';

/** The sites switched off for this search, starting from `initial` (a resumed search). */
export function useDisabledSites(initial: readonly string[] | undefined) {
  const [disabledSiteIds, setDisabledSiteIds] = useState<Set<string>>(() => new Set(initial));

  const enableAllSites = useCallback(() => setDisabledSiteIds(new Set()), []);

  const toggleSite = useCallback((siteId: string) => {
    setDisabledSiteIds((prev) => {
      const next = new Set(prev);
      if (next.has(siteId)) next.delete(siteId);
      else next.add(siteId);
      return next;
    });
  }, []);

  return { disabledSiteIds, toggleSite, enableAllSites };
}
