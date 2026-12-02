import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { api, type DuplicatePolicyRun } from '@/api';
import { queryKeys } from '@/lib/query-keys';

export function useDuplicateSettings(options: { enabled?: boolean } = {}) {
  return useQuery({
    queryKey: queryKeys.duplicates.settings(),
    queryFn: () => api.getDuplicateSettings(),
    enabled: options.enabled ?? true
  });
}

export function useUpdateDuplicateSettings() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (settings: { enabled: false }) =>
      api.updateDuplicateSettings(settings),
    onSuccess: (settings) => {
      queryClient.setQueryData(queryKeys.duplicates.settings(), settings);
      queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.settings() });
    }
  });
}

export function useDuplicatePolicyStatus(
  options: { enabled?: boolean; watch?: boolean } = {}
) {
  return useQuery({
    queryKey: queryKeys.duplicates.policyStatus(),
    queryFn: () => api.getDuplicatePolicyStatus(),
    enabled: options.enabled ?? true,
    refetchInterval: (query) => policyStatusInterval(query.state.data, options.watch ?? false)
  });
}

/**
 * How often the policy status is asked again: often while a run is queued or running, so its
 * progress moves, slowly while the page watches for runs started elsewhere, otherwise never.
 */
export const policyStatusInterval = (
  status: { queued: boolean; latestRun: Pick<DuplicatePolicyRun, 'status'> | null } | undefined,
  watch: boolean
): number | false =>
  status?.queued || status?.latestRun?.status === 'running' ? 800 : watch ? 30_000 : false;

export function usePreviewDuplicatePolicy() {
  return useMutation({ mutationFn: api.previewDuplicatePolicy });
}

export function useConfirmDuplicatePolicy() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: api.confirmDuplicatePolicy,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.settings() });
      // The worker polls for queued runs every 2 s; the enabled policy then
      // keeps the status query watching, so a miss here only delays the view.
      globalThis.setTimeout(() => {
        queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.policyStatus() });
      }, 2500);
    }
  });
}

export function useRetryDuplicatePolicy() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.retryDuplicatePolicy(),
    onSuccess: () => {
      globalThis.setTimeout(() => {
        queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.policyStatus() });
      }, 1800);
    }
  });
}
