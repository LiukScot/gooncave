import { useCallback, useEffect } from 'react';

import { useOpenPostLink } from './useOpenPostLink';

import type { LibraryAwarePost } from '@/api';
import { TAG_SEARCH_DELAY_MS } from '@/features/library/tagInputTokens';

/**
 * A tag search box shared by the Gallery and Explore. The typed text (`input`) is applied as
 * the search (`query`) once typing pauses. A link to a post opens the post instead, and the
 * box goes back to the current search, so the link never becomes a filter and closing the
 * post returns to the results as they were. Returns the function that applies a value now.
 */
export function useTagSearchBox({
  input,
  query,
  setInput,
  setQuery,
  openPost
}: {
  input: string;
  query: string;
  setInput: (value: string) => void;
  setQuery: (value: string) => void;
  openPost: (post: LibraryAwarePost) => void;
}): (value: string) => void {
  const openPostLink = useOpenPostLink(openPost);
  const apply = useCallback(
    (value: string) => {
      const link = openPostLink(value);
      if (link === 'search') setQuery(value.trim());
      else if (link === 'opened') setInput(query);
    },
    [openPostLink, query, setInput, setQuery]
  );

  useEffect(() => {
    const timer = window.setTimeout(() => apply(input), TAG_SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [apply, input]);

  return apply;
}
