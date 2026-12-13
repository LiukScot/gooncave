import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo, useState } from 'react';

import { buildProviderMeta, formatNextSearch } from './fileDetailText';
import type { FetchState, ProviderMeta } from './fileDetailTypes';
import { buildProviderHighlights, canonicalizeSourceKey } from './sections';

import { api, type ProviderRun, type SourceSettings } from '@/api';
import { useExtraSettings } from '@/hooks/settings';
import { queryKeys } from '@/lib/query-keys';
import { logDeveloper } from '@/lib/windowErrorLog';

const IDLE: FetchState = { loading: false, error: null };
const NO_PROVIDER_RUNS: readonly ProviderRun[] = [];

/**
 * The open file's source search: its matches as the Sources dialog shows them, when the next
 * automatic search runs, and a search the person starts. A scan's state belongs to its file, so
 * another file opened meanwhile never shows it.
 */
export function useFileSources(
  fileId: string | null,
  sourceSettings: SourceSettings,
  booruSiteNameById: Record<string, string>
) {
  const queryClient = useQueryClient();
  const [scan, setScan] = useState<(FetchState & { fileId: string }) | null>(null);
  // A queued file's place costs the core a read of the whole queue: only Debug info shows it.
  const { debugInfo } = useExtraSettings();
  const providersQuery = useQuery({
    queryKey: [...queryKeys.files.providers(fileId ?? ''), debugInfo],
    queryFn: () => api.getProviders(fileId as string, debugInfo),
    enabled: Boolean(fileId)
  });
  const providersError = providersQuery.error;
  useEffect(() => {
    if (providersError) {
      logDeveloper(`The source search status of a file did not load: ${providersError.message}`);
    }
  }, [providersError]);
  const providerRuns = providersQuery.data?.providers;
  const nextSearch = providersQuery.data?.nextSearch ?? null;

  const displayFilterActive = (sourceSettings.displayInitialized ?? false) || sourceSettings.display.length > 0;
  const displaySet = useMemo(
    () => new Set(displayFilterActive ? sourceSettings.display.map(canonicalizeSourceKey) : []),
    [displayFilterActive, sourceSettings.display]
  );
  const highlights = useMemo(
    () =>
      buildProviderHighlights(providerRuns ?? NO_PROVIDER_RUNS, {
        displayFilterActive,
        displaySet,
        booruSiteNameById
      }),
    [booruSiteNameById, displayFilterActive, displaySet, providerRuns]
  );
  const meta = useMemo<ProviderMeta | null>(
    () => (providerRuns ? buildProviderMeta(providerRuns, nextSearch) : null),
    [nextSearch, providerRuns]
  );

  const runAll = useCallback(async () => {
    if (!fileId) return;
    setScan({ fileId, loading: true, error: null });
    const results = await Promise.allSettled([api.runProvider(fileId, 'saucenao'), api.runProvider(fileId, 'fluffle')]);
    // The scan saved its matches, and copied the tags of the ones it trusts.
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.files.providers(fileId) }),
      queryClient.invalidateQueries({ queryKey: queryKeys.files.tags(fileId) })
    ]);
    const failure = results.find((r): r is PromiseRejectedResult => r.status === 'rejected');
    const error = failure
      ? failure.reason instanceof Error ? failure.reason.message : String(failure.reason)
      : null;
    setScan((current) => (current?.fileId === fileId ? { ...current, loading: false, error } : current));
  }, [fileId, queryClient]);

  // Read on every render, so the caller's clock counts it down.
  const nextAutoScanText = formatNextSearch(nextSearch);
  const state = scan?.fileId === fileId ? scan : IDLE;
  return useMemo(
    () => ({ highlights, meta, nextAutoScanText, displayFilterActive, state, runAll }),
    [displayFilterActive, highlights, meta, nextAutoScanText, runAll, state]
  );
}
