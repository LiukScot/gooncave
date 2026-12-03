import { useNavigate } from '@tanstack/react-router';
import { useEffect, useRef } from 'react';
import { toast } from 'sonner';

import type { ExploreController } from './useExploreController';

import type { ExploreSiteError } from '@/api';

/** How long a site that was reported offline stays quiet before it is reported again. */
const OFFLINE_TOAST_COOLDOWN_MS = 5 * 60_000;
const offlineToastShownAt = new Map<string, number>();

/** Errors of this search that a toast is not showing yet; offline sites only once per cooldown. */
function newSiteErrors(siteErrors: ExploreSiteError[], shown: Map<ExploreSiteError, string>, now: number) {
  return siteErrors.filter((siteError) => {
    if (shown.has(siteError)) return false;
    if (siteError.code !== 'SITE_OFFLINE') return true;
    // A site that is down stays down for a while: every search and refresh would repeat it.
    const last = offlineToastShownAt.get(siteError.siteId);
    if (last !== undefined && now - last < OFFLINE_TOAST_COOLDOWN_MS) return false;
    offlineToastShownAt.set(siteError.siteId, now);
    return true;
  });
}

export function useSiteErrorToasts(
  siteErrors: ExploreController['siteErrors'],
  retrySearch: ExploreController['retrySearch'],
  online: boolean
) {
  const navigate = useNavigate();
  // Read rather than depended on: reconnecting must not show again the errors of an offline search.
  const onlineRef = useRef(online);
  onlineRef.current = online;
  const retryRef = useRef(retrySearch);
  retryRef.current = retrySearch;
  const toastsRef = useRef(new Map<ExploreSiteError, string>());
  // A site that failed is named rather than silently dropped: an expired API key looks
  // exactly like "no results" otherwise. Each page adds its errors to the ones already shown.
  useEffect(() => {
    const toasts = toastsRef.current;
    for (const [siteError, id] of toasts) {
      if (siteErrors.includes(siteError)) continue;
      toast.dismiss(id);
      toasts.delete(siteError);
    }
    // Offline every site fails: the heading already says Offline, and saved results still show.
    if (!onlineRef.current) return;
    for (const siteError of newSiteErrors(siteErrors, toasts, Date.now())) {
      const id = `explore-site-error-${siteError.siteId}`;
      toast.error(`${siteError.siteName}: ${siteError.error}`, {
        id,
        duration: 10_000,
        action: { label: 'Retry search', onClick: () => void retryRef.current() },
        // An account cannot fix a site that is down.
        cancel:
          siteError.code === 'SITE_OFFLINE'
            ? undefined
            : { label: 'Check accounts', onClick: () => void navigate({ to: '/app/settings/accounts' }) }
      });
      toasts.set(siteError, id);
    }
  }, [siteErrors, navigate]);
  useEffect(() => {
    const toasts = toastsRef.current;
    return () => {
      for (const id of toasts.values()) toast.dismiss(id);
      toasts.clear();
    };
  }, []);
}
