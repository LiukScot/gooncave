import { useEffect, useMemo } from 'react';

import { buildTagGroups, buildTagSourceSummary } from './sections';
import { useFileTagActions } from './useFileTagActions';

import type { FavoriteSourceLink, FileTag } from '@/api';
import { notifyActionError } from '@/features/explore/actionToast';
import { useFileTags } from '@/hooks/tags';

const NO_TAGS: FileTag[] = [];
const NO_IMPLIED_TAGS: string[] = [];
const NO_FAVORITE_SOURCES: FavoriteSourceLink[] = [];

/**
 * The open file's tags, grouped for the panel, with the sites they came from and the actions that
 * change them. Read from the open file's own query: what the neighbours already loaded shows in the
 * render where the file changes, and a late answer about another file cannot show here.
 */
export function useOpenFileTags(fileId: string | null, siteNameById: Record<string, string>) {
  const tagsQuery = useFileTags(fileId);
  const tagsError = tagsQuery.error;
  useEffect(() => {
    if (tagsError) notifyActionError('Could not update the tags', tagsError);
  }, [tagsError]);
  const fileTags = tagsQuery.data?.tags ?? NO_TAGS;
  const favoriteSources = tagsQuery.data?.favoriteSources;
  const tagActions = useFileTagActions(fileId);
  const tagGroups = useMemo(() => buildTagGroups(fileTags), [fileTags]);
  const tagSourceSummary = useMemo(
    () => buildTagSourceSummary(fileTags, siteNameById, favoriteSources),
    [siteNameById, favoriteSources, fileTags]
  );
  return {
    tagGroups,
    impliedTags: tagsQuery.data?.implied ?? NO_IMPLIED_TAGS,
    tagSourceSummary,
    favoriteSourceLinks: tagsQuery.data?.favoriteSourceLinks ?? NO_FAVORITE_SOURCES,
    tagActions,
    // A refetch behind tags that are already on screen is not "updating".
    tagsLoading: tagsQuery.isLoading || tagActions.tagActionLoading
  };
}
