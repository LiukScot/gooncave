import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';

import { api, type SourceSettings } from '@/api';
import { queryKeys } from '@/lib/query-keys';

/**
 * Call it after a change to the targets, the sites or the SauceNAO key: they decide when the core
 * searches each file next, and the counts in Settings.
 */
export const refreshSourceSearches = (queryClient: QueryClient) => {
  void queryClient.invalidateQueries({ queryKey: queryKeys.sources.all });
  void queryClient.invalidateQueries({ queryKey: queryKeys.files.all });
};

export function useSources(options: { enabled?: boolean } = {}) {
  return useQuery({
    queryKey: queryKeys.sources.list(),
    queryFn: () => api.getSources(),
    enabled: options.enabled ?? true
  });
}

export function useUpdateSourceSettings() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (settings: SourceSettings) => api.updateSourceSettings(settings),
    onSuccess: () => {
      refreshSourceSearches(queryClient);
    }
  });
}
