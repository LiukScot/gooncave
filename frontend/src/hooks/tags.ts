import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { api, type FileTagRefreshStatus } from '@/api';
import { queryKeys } from '@/lib/query-keys';

export function useFileTags(
  fileId: string | null,
  options: { enabled?: boolean } = {}
) {
  return useQuery({
    queryKey: queryKeys.files.tags(fileId ?? ''),
    queryFn: () => api.getFileTags(fileId as string),
    enabled: Boolean(fileId) && (options.enabled ?? true)
  });
}

export function useRefreshFileTags() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      fileId,
      onStatus
    }: {
      fileId: string;
      onStatus?: (status: FileTagRefreshStatus) => void;
    }) => api.refreshFileTags(fileId, onStatus),
    onSuccess: (tags, { fileId }) => {
      queryClient.setQueryData(queryKeys.files.tags(fileId), tags);
    },
    // A refresh that failed halfway can still have changed the tags.
    onSettled: (_tags, _error, { fileId }) => {
      queryClient.invalidateQueries({ queryKey: queryKeys.files.tags(fileId) });
      // A Target among the tags ends the automatic searches.
      queryClient.invalidateQueries({ queryKey: queryKeys.files.providers(fileId) });
    }
  });
}

export function useAddManualTag() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      fileId,
      tag,
      category
    }: {
      fileId: string;
      tag: string;
      category: string;
    }) => api.addManualTag(fileId, tag, category),
    onSuccess: (_data, variables) => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.files.tags(variables.fileId)
      });
    }
  });
}

export function useSuppressFileTags() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ fileId, tags }: { fileId: string; tags: string[] }) =>
      api.suppressFileTags(fileId, tags),
    onSuccess: ({ tags, implied }, { fileId }) => {
      queryClient.setQueryData<Awaited<ReturnType<typeof api.getFileTags>>>(
        queryKeys.files.tags(fileId),
        (shown) => shown && { ...shown, tags, implied }
      );
      // A removed tag changes which files the gallery filter matches.
      queryClient.invalidateQueries({ queryKey: queryKeys.files.all });
    }
  });
}

