import { useEffect, useRef } from 'react';

import {
  rememberExploreQuery,
  writeExploreSnapshot,
  type ExploreQuery,
  type ExploreSnapshot
} from './exploreSnapshot';

import { EXPLORE_SCROLL_KEY, takeListScrollY } from '@/features/shell/windowScroll';

type Shown = Pick<
  ExploreSnapshot,
  'isHistory' | 'posts' | 'siteErrors' | 'hasMore' | 'subscriptionNewestAt'
> & { searchKey: string; query: ExploreQuery };

/**
 * Keeps the search on screen for the reader's return when the view unmounts: the query
 * always, the results and the place in them when there are any. `leave` stops the search
 * and hands over where its sites and feed had got to.
 */
export function useExploreSnapshotOnLeave(
  shown: Shown,
  leave: () => Pick<ExploreSnapshot, 'streams' | 'subscriptionCursor' | 'seen'>
): void {
  // Read at unmount: the cleanup would otherwise close over the first render.
  const latestRef = useRef({ shown, leave });
  latestRef.current = { shown, leave };

  useEffect(
    () => () => {
      const { shown: latest, leave: stop } = latestRef.current;
      const progress = stop();
      const scrollY = takeListScrollY(EXPLORE_SCROLL_KEY);
      rememberExploreQuery(latest.query);
      // An empty list is not worth coming back to, and would only stop the
      // next visit from searching.
      if (!latest.posts.length) return;
      writeExploreSnapshot({
        key: latest.searchKey,
        isHistory: latest.isHistory,
        posts: latest.posts,
        siteErrors: latest.siteErrors,
        hasMore: latest.hasMore,
        subscriptionNewestAt: latest.subscriptionNewestAt,
        ...progress,
        scrollY
      });
    },
    []
  );
}
