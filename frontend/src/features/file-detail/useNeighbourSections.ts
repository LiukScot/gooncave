import { useMemo } from 'react';

import type { PreviewSections } from './fileDetailTypes';
import { buildTagGroups, buildTagSourceSummary } from './sections';

import type { FileTag } from '@/api';
import { useFileTags } from '@/hooks/tags';

const sectionsOf = (
  data: { tags?: readonly FileTag[]; favoriteSources?: readonly string[] } | undefined,
  booruSiteNameById: Record<string, string>
): PreviewSections => ({
  tagGroups: buildTagGroups(data?.tags ?? []),
  tagSourceSummary: buildTagSourceSummary(data?.tags ?? [], booruSiteNameById, data?.favoriteSources)
});

/**
 * The tags of the files either side of the open one. Fetched, not just prefetched: the preview
 * panels show them while a swipe is in flight, so a file slides in already filled.
 */
export function useNeighbourSections(
  prevId: string | null,
  nextId: string | null,
  booruSiteNameById: Record<string, string>
) {
  const prev = useFileTags(prevId).data;
  const next = useFileTags(nextId).data;
  const prevSections = useMemo(() => sectionsOf(prev, booruSiteNameById), [booruSiteNameById, prev]);
  const nextSections = useMemo(() => sectionsOf(next, booruSiteNameById), [booruSiteNameById, next]);
  return { prevSections, nextSections };
}
