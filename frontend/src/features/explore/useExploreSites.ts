import { useMemo } from 'react';

import type { BooruSite, ExploreSort } from '@/api';
import { useBooruEngineCatalog, useBooruSites } from '@/hooks/booru-sites';
import { useSubscriptionPools, useSubscriptionTags } from '@/hooks/settings';

export type ExploreSiteOption = BooruSite & {
  /** The engine has a vote API at all. */
  supportsVote: boolean;
  /** …and this account can actually use it. */
  canVote: boolean;
  /** The booru takes favorites and this account has the key to send one. */
  canFavorite: boolean;
  supportedExploreSorts: Array<'new' | 'hot' | 'popular'>;
  supportsExploreTagSearch: boolean;
};

const credentialsReady = (site: BooruSite): boolean => {
  switch (site.engineCredentialSchema) {
    case 'username+apikey':
    case 'userid+apikey':
      return Boolean(site.username) && site.hasApiKey;
    case 'username+session-cookie':
      return Boolean(site.username) && site.hasSessionCookie;
    case 'apikey-only':
    case 'token':
      return site.hasApiKey;
    case 'none':
      return true;
  }
};

/**
 * The sites Explore can search for the order and search on screen, and the ones each search
 * asks: the sites left on, or in Subscriptions the ones that hold a followed tag, artist or pool.
 */
export function useExploreSites({
  sort,
  tagQuery,
  disabledSiteIds
}: {
  sort: ExploreSort;
  tagQuery: string;
  disabledSiteIds: ReadonlySet<string>;
}) {
  const sitesQuery = useBooruSites();
  const catalogQuery = useBooruEngineCatalog();
  const subscriptionTags = useSubscriptionTags();
  const subscriptionPools = useSubscriptionPools();

  const searchableSites: ExploreSiteOption[] = useMemo(() => {
    const catalogByType = new Map(
      (catalogQuery.data?.engines ?? []).map((engine) => [engine.type, engine])
    );
    return (sitesQuery.data ?? [])
      .filter((site) => {
        const engine = catalogByType.get(site.engine);
        if (!site.enabled || !engine?.defaultCapabilities.search) return false;
        if (sort === 'subscribed' || sort === 'history') return true;
        if (!engine.supportedExploreSorts.includes(sort)) return false;
        return !tagQuery.trim() || engine.supportsExploreTagSearch;
      })
      .map((site) => {
        const engine = catalogByType.get(site.engine)!;
        return {
          ...site,
          supportsVote: engine.defaultCapabilities.vote,
          canVote: engine.defaultCapabilities.vote && credentialsReady(site),
          canFavorite:
            engine.defaultCapabilities.favorites && credentialsReady(site),
          supportedExploreSorts: engine.supportedExploreSorts,
          supportsExploreTagSearch: engine.supportsExploreTagSearch
        };
      });
  }, [sitesQuery.data, catalogQuery.data, sort, tagQuery]);

  // Followed artists run as tag searches on the boorus, so here they count as searches.
  const subscribedTags = useMemo(
    () => [...(subscriptionTags.data?.tags ?? []), ...(subscriptionTags.data?.artists ?? [])],
    [subscriptionTags.data?.tags, subscriptionTags.data?.artists]
  );
  const subscribedArtistSiteIds = useMemo(
    () =>
      new Set(
        searchableSites
          .filter(
            (site) =>
              site.engine === 'furaffinity' && credentialsReady(site)
          )
          .map((site) => site.id)
      ),
    [searchableSites]
  );
  const subscribedPools = useMemo(
    () => subscriptionPools.data?.pools ?? [],
    [subscriptionPools.data?.pools]
  );
  const subscribedPoolSiteIds = useMemo(
    () => new Set(subscribedPools.map((pool) => pool.siteId)),
    [subscribedPools]
  );
  const hasSubscriptions =
    subscribedTags.length > 0 ||
    subscribedArtistSiteIds.size > 0 ||
    subscribedPools.length > 0;
  const subscriptionKey =
    sort === 'subscribed'
      ? JSON.stringify([
          subscribedTags,
          subscribedPools.map((pool) => `${pool.siteId}:${pool.poolId}`)
        ])
      : '';
  const activeSiteIds = useMemo(
    () =>
      searchableSites
        // History has no filters to show, so Explore's must not narrow it.
        .filter((site) => sort === 'history' || !disabledSiteIds.has(site.id))
        .filter((site) => {
          if (sort !== 'subscribed') return true;
          if (site.engine === 'furaffinity') {
            return subscribedArtistSiteIds.has(site.id);
          }
          return (
            subscribedTags.length > 0 || subscribedPoolSiteIds.has(site.id)
          );
        })
        .map((site) => site.id),
    [
      searchableSites,
      disabledSiteIds,
      sort,
      subscribedArtistSiteIds,
      subscribedPoolSiteIds,
      subscribedTags.length
    ]
  );
  const activeSiteKey = activeSiteIds.join(',');

  const siteById = useMemo(
    () => new Map(searchableSites.map((site) => [site.id, site])),
    [searchableSites]
  );

  return {
    noAccounts: sitesQuery.data?.length === 0,
    searchableSites,
    siteById,
    activeSiteIds,
    activeSiteKey,
    subscriptionKey,
    hasSubscriptions,
    subscribedTags,
    subscribedPools,
    subscriptionAliases: subscriptionTags.data?.aliases,
    sitesLoaded: sitesQuery.isSuccess && catalogQuery.isSuccess,
    subscriptionsLoaded: subscriptionTags.isSuccess && subscriptionPools.isSuccess,
    subscriptionsLoading: subscriptionTags.isLoading || subscriptionPools.isLoading
  };
}
