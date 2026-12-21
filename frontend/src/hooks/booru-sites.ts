import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { refreshSourceSearches } from './sources';

import { api, type BooruEngineType, type BooruSite } from '@/api';
import { queryKeys } from '@/lib/query-keys';

type BooruCreatePayload = Parameters<typeof api.createBooruSite>[0];
type BooruUpdatePayload = Parameters<typeof api.updateBooruSite>[1];

export function useBooruSites(options: { enabled?: boolean } = {}) {
  return useQuery<BooruSite[]>({
    queryKey: queryKeys.booruSites.list(),
    queryFn: () => api.getBooruSites(),
    enabled: options.enabled ?? true
  });
}

export function useBooruEngineCatalog(options: { enabled?: boolean } = {}) {
  return useQuery({
    queryKey: queryKeys.booruSites.engineCatalog(),
    queryFn: () => api.getBooruEngineCatalog(),
    enabled: options.enabled ?? true,
    staleTime: 5 * 60_000
  });
}

export function useDetectBooruEngine() {
  return useMutation({
    mutationFn: (baseUrl: string) => api.detectBooruEngine(baseUrl)
  });
}

export function useCreateBooruSite() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (payload: BooruCreatePayload) => api.createBooruSite(payload),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.booruSites.list() });
      queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.settings() });
      refreshSourceSearches(queryClient);
    }
  });
}

const CREDENTIAL_KEYS = ['baseUrl', 'engine', 'username', 'apiKey', 'sessionCookie'];

export function useUpdateBooruSite() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, payload }: { id: string; payload: BooruUpdatePayload }) =>
      api.updateBooruSite(id, payload),
    onSuccess: (_, { id, payload }) => {
      // The core forgets what the site answered about the old address or credentials; so does
      // the page's last check. A check is not enabled on its own, so this sends no request.
      if (CREDENTIAL_KEYS.some((key) => key in payload)) {
        void queryClient.resetQueries({ queryKey: queryKeys.booruSites.access(id) });
      }
      queryClient.invalidateQueries({ queryKey: queryKeys.booruSites.list() });
      queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.settings() });
      refreshSourceSearches(queryClient);
    }
  });
}

export function useDeleteBooruSite() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      id,
      downloaded
    }: {
      id: string;
      downloaded: 'keep' | 'delete';
    }) => api.deleteBooruSite(id, downloaded),
    // A failed delete on disk still removed the account and its posts.
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.booruSites.list() });
      queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.settings() });
      // The site's posts left the library too.
      refreshSourceSearches(queryClient);
      queryClient.invalidateQueries({ queryKey: queryKeys.favorites.all });
    }
  });
}

/** Live progress of a tag re-read; only polled while one is running. */
export function useBooruTagRefresh(enabled: boolean) {
  return useQuery({
    queryKey: queryKeys.booruSites.tagRefresh(),
    queryFn: () => api.getBooruTagRefresh(),
    refetchInterval: enabled ? 2_000 : false
  });
}

export function useStartBooruTagRefresh() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => api.refreshBooruSiteTags(id),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.booruSites.tagRefresh()
      });
    }
  });
}

export function useCancelBooruTagRefresh() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.cancelBooruTagRefresh(),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.booruSites.tagRefresh()
      });
    }
  });
}

/** Asks the site what works. The core keeps the answer, so the site list is read again after it. */
export function useSiteAccessCheck(id: string) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: queryKeys.booruSites.access(id),
    queryFn: async () => {
      const found = await api.testBooruSite(id);
      void queryClient.invalidateQueries({ queryKey: queryKeys.booruSites.list() });
      return found;
    },
    enabled: false,
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false
  });
}

export type { BooruEngineType };
