import { useNavigate } from '@tanstack/react-router';
import { useCallback, useEffect, useState } from 'react';

import type { ExploreQuery } from './exploreSnapshot';
import { useRememberSearch } from './recentSearches';
import { useOpenPostLink } from './useOpenPostLink';

import type { ExploreFeed, ExplorePost } from '@/api';
import { TAG_SEARCH_DELAY_MS } from '@/features/library/tagInputTokens';
import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * Explore's search box: the text typed (`tagInput`) and the search applied (`tagQuery`).
 * Typing applies after a pause; a link to a post opens the post instead of searching it.
 * A search handed over from the Gallery replaces the one on screen.
 */
export function useExploreSearch({
  resumed,
  feed,
  onExploreRoute,
  showLinkedPost
}: {
  resumed: ExploreQuery | null;
  feed: ExploreFeed | undefined;
  onExploreRoute: boolean;
  showLinkedPost: (post: ExplorePost) => void;
}) {
  const navigate = useNavigate();
  const [tagInput, setTagInput] = useState(resumed?.tagInput ?? '');
  const [tagQuery, setTagQuery] = useState(resumed?.tagQuery ?? '');

  const openPostLink = useOpenPostLink(showLinkedPost);
  /**
   * Searches for `value`, or opens the post when it is a link to one. The box goes back to the
   * current search, so the link never becomes a filter and closing the post returns to the
   * results as they were.
   */
  const applySearch = useCallback(
    (value: string) => {
      const link = openPostLink(value);
      if (link === 'search') setTagQuery(value.trim());
      else if (link === 'opened') setTagInput(tagQuery);
    },
    [openPostLink, tagQuery]
  );
  const rememberSearch = useRememberSearch();
  const submitSearch = useCallback(() => {
    rememberSearch(tagInput);
    applySearch(tagInput);
  }, [applySearch, rememberSearch, tagInput]);
  const searchNow = useCallback(
    (value: string) => {
      rememberSearch(value);
      setTagInput(value);
      applySearch(value);
    },
    [applySearch, rememberSearch]
  );

  // Remote search is costlier than the local gallery query, but it should
  // still behave like the same control. Abort handling in reload ensures a
  // slower older search cannot replace a newer one.
  useEffect(() => {
    const timer = window.setTimeout(() => {
      applySearch(tagInput);
    }, TAG_SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [applySearch, tagInput]);

  const pendingSearch = useExploreUiStore((state) => state.pendingSearch);
  const setPendingSearch = useExploreUiStore((state) => state.setPendingSearch);

  // The feeds have no search box, so a handed-over search shows in Explore. An empty one
  // (Explore tapped again in the menu) only clears the search.
  useEffect(() => {
    if (!onExploreRoute || pendingSearch === null) return;
    setPendingSearch(null);
    setTagInput(pendingSearch);
    setTagQuery(pendingSearch);
    if (pendingSearch && feed) {
      void navigate({ to: '/app/explore', replace: true, search: {} });
    }
  }, [feed, navigate, onExploreRoute, pendingSearch, setPendingSearch]);

  return {
    tagInput,
    setTagInput,
    tagQuery,
    setTagQuery,
    submitSearch,
    searchNow,
    rememberSearch
  };
}
