import { useMemo } from 'react';

import { exploreBlacklist } from '@/features/settings/blacklist';
import { useBlacklistSettings } from '@/hooks/settings';

/**
 * Blacklisted tags for the search on screen, and whether the blacklist has loaded. Explore
 * filters on the client because the results already carry their tags, and because the boorus
 * cap how many terms one query may hold.
 */
export function useExploreHiddenTags(subscriptions: boolean, tagQuery: string) {
  const { tags, applyToExplore, applyToSubscriptions, loaded } = useBlacklistSettings();
  const hidden = useMemo(
    () => new Set(exploreBlacklist({ tags, applyToExplore, applyToSubscriptions }, subscriptions, tagQuery)),
    // The settings object is new on every render; its fields are not.
    [applyToExplore, applyToSubscriptions, tags, subscriptions, tagQuery]
  );
  return { tags: hidden, loaded, empty: loaded && tags.length === 0 };
}
