import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';

import { api, type SourceResponse, type SourceSettings } from '@/api';
import { queryKeys } from '@/lib/query-keys';

/**
 * Call it after a change to the targets, the sites or the SauceNAO key: they decide when the core
 * searches each file next, and the counts in Settings.
 */
export const refreshSourceSearches = (queryClient: QueryClient) => {
  void queryClient.invalidateQueries({ queryKey: queryKeys.sources.all });
  void queryClient.invalidateQueries({ queryKey: queryKeys.files.all });
};

export function useSources(options: { enabled?: boolean; onlyIfMissing?: boolean } = {}) {
  return useQuery({
    queryKey: queryKeys.sources.list(),
    queryFn: () => api.getSources(),
    enabled: (query) => options.enabled !== false && (!options.onlyIfMissing || query.state.data === undefined)
  });
}

/**
 * Shows the new settings at once and puts the previous ones back if the save fails. The counts
 * that depend on them load afterwards: they take a moment on a large library.
 */
export function useUpdateSourceSettings() {
  const queryClient = useQueryClient();
  const key = queryKeys.sources.list();
  return useMutation({
    mutationFn: (settings: Partial<SourceSettings>) => api.updateSourceSettings(settings),
    // Keep successive edits to the same preference in order.
    scope: { id: 'source-settings' },
    onMutate: async (settings) => {
      await queryClient.cancelQueries({ queryKey: key });
      const previous = queryClient.getQueryData<SourceResponse>(key);
      if (previous) {
        queryClient.setQueryData<SourceResponse>(key, { ...previous, settings: { ...previous.settings, ...settings } });
      }
      return { previous };
    },
    onError: (_error, _settings, context) => {
      if (context?.previous) queryClient.setQueryData(key, context.previous);
    },
    onSettled: () => {
      refreshSourceSearches(queryClient);
    }
  });
}

export function useSearchSourcesAgain() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.searchSourcesAgain(),
    onSuccess: () => {
      refreshSourceSearches(queryClient);
    }
  });
}
