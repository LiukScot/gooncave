import { useCallback, useEffect, useState } from 'react';

import { needsDuplicateRescan } from './galleryDuplicateStacks';

import { api, type DuplicateGroup } from '@/api';

const MAX_COMPARISONS = 100_000;

/**
 * The duplicate groups the gallery stacks, from the last finished scan. Asks once the gallery
 * shows files, and starts a rescan in the background when the library changed since.
 * `userId` is undefined for a core without duplicate matching.
 */
export function useDuplicateGroups(userId: string | undefined, onGallery: boolean, hasFiles: boolean) {
  const [groups, setGroups] = useState<DuplicateGroup[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const reset = useCallback(() => {
    setGroups(null);
    setError(null);
  }, []);

  useEffect(reset, [userId, reset]);

  useEffect(() => {
    if (!onGallery) reset();
  }, [onGallery, reset]);

  useEffect(() => {
    if (!userId || !onGallery || !hasFiles || groups !== null) return;
    setError(null);
    let active = true;
    const fail = (failure: unknown) => {
      if (active) setError(failure instanceof Error ? failure.message : String(failure));
    };
    void api.getDuplicateScanStatus().then((status) => {
      if (!active) return;
      // A rescan keeps the previous result, so its stacks hold until the new one is done.
      if (status.result) {
        setGroups(status.result.groups);
        if (status.result.stats.comparisons >= MAX_COMPARISONS) {
          setError('Comparison limit reached; some visual copies may remain separate.');
        }
      } else {
        // Never hold the gallery behind work over the entire library. Applying
        // groups after cards are visible would also move the reader's current
        // position, so this run warms the result for the next gallery visit.
        setGroups([]);
      }
      if (!needsDuplicateRescan(status)) return;
      void api.startDuplicateScan({
        intent: 'automatic',
        mediaType: 'ALL',
        maxComparisons: MAX_COMPARISONS
      }).catch(fail);
    }).catch(fail);
    return () => {
      active = false;
    };
  }, [userId, onGallery, hasFiles, groups]);

  return { groups, error, reset };
}
