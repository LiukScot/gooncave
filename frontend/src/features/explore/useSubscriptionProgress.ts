import { useEffect, useState } from 'react';

import { api } from '@/api';

/** How often a Subscriptions feed waiting for its first page asks how far the sync got. */
export const PROGRESS_CHECK_MS = 500;

export type SubscriptionProgress = {
  read: number;
  total: number;
  sites: string[];
  /** Sites taking over twice their usual time on this device. */
  slowSites: string[];
  /** Every site measured is slow, so the connection is. */
  slowConnection: boolean;
};

const SITE_LIST = new Intl.ListFormat('en', { type: 'conjunction' });

/**
 * What the waiting feed says: the sites the sync reads, and how many of its searches it read
 * when there is more than one, as one search goes from none read to done with nothing between.
 * A `total` of 0 is a feed page reading older posts of `sites`. `slow` says why it takes longer
 * than usual: the connection, or the sites slower than they usually are.
 */
export const syncProgressText = ({ read, total, sites, slowSites, slowConnection }: SubscriptionProgress) => ({
  label:
    total === 0
      ? `Looking for older ${SITE_LIST.format(sites)} posts…`
      : sites.length
        ? `Loading ${SITE_LIST.format(sites)} posts…`
        : 'Reading your searches…',
  count: total > 1 ? `${read} of ${total}` : null,
  slow: slowConnection
    ? 'Your connection is slower than usual.'
    : slowSites.length
      ? `${SITE_LIST.format(slowSites)} ${slowSites.length > 1 ? 'are' : 'is'} answering slower than usual.`
      : null
});

/**
 * The searches the running Subscriptions sync has read, or the sites a feed page reads older
 * posts of, asked every half second while `active`. `null` until a sync reports, and again once
 * `active` turns off.
 */
export function useSubscriptionProgress(active: boolean): SubscriptionProgress | null {
  const [progress, setProgress] = useState<SubscriptionProgress | null>(null);
  useEffect(() => {
    setProgress(null);
    if (!active) return;
    // A check still running when the feed shows is left to finish and ignored: cancelling it
    // would end a request of the page in failure for nothing.
    let stopped = false;
    const check = () => {
      api
        .subscriptionProgress()
        .then(({ read, total, sites, slowSites, slowConnection }) => {
          if (stopped) return;
          setProgress(
            read === null || total === null
              ? null
              : { read, total, sites: sites ?? [], slowSites, slowConnection }
          );
        })
        .catch((error: unknown) => {
          if (stopped) return;
          console.error('[developer] Cannot read the subscriptions sync progress:', error);
        });
    };
    check();
    const timer = window.setInterval(check, PROGRESS_CHECK_MS);
    return () => {
      window.clearInterval(timer);
      stopped = true;
    };
  }, [active]);
  return progress;
}
