import { useNavigate } from '@tanstack/react-router';
import { useCallback, useEffect, useState } from 'react';

import type { ExploreQuery } from './exploreSnapshot';
import { useRememberSearch } from './recentSearches';
import { useTagSearchBox } from './useTagSearchBox';

import type { ExploreFeed, ExplorePost } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * Explore's search box: the text typed (`tagInput`) and the search applied (`tagQuery`).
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

  const applySearch = useTagSearchBox({
    input: tagInput,
    query: tagQuery,
    setInput: setTagInput,
    setQuery: setTagQuery,
    openPost: showLinkedPost
  });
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
