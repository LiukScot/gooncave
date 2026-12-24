import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';

import { api } from '@/api';
import { queryKeys } from '@/lib/query-keys';

/** The core asks GitHub at most once a day; asking the core again finds its answer in an app left open. */
const ASK_CORE_MS = 60 * 60 * 1000;
/** Often enough for the progress bar to move steadily. */
const INSTALL_POLL_MS = 500;

/** "2.12.0" for the release tag "v2.12.0". */
export const versionName = (tag: string): string => tag.replace(/^v/, '');

export function useAppUpdate() {
  return useQuery({
    queryKey: queryKeys.appUpdate,
    queryFn: api.getAppUpdate,
    staleTime: Infinity,
    refetchInterval: ASK_CORE_MS,
    retry: false
  });
}

/** How the install goes, where the app installs its own updates; no data elsewhere. */
export function useUpdateInstall() {
  const update = useAppUpdate().data;
  return useQuery({
    queryKey: queryKeys.updateInstall,
    queryFn: api.getUpdateInstall,
    enabled: update?.newer === true && update.installs,
    refetchInterval: (query) => (query.state.data?.state === 'installing' ? INSTALL_POLL_MS : false)
  });
}

export function useInstallUpdate() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: api.installUpdate,
    onSuccess: (install) => queryClient.setQueryData(queryKeys.updateInstall, install),
    onError: (error) => toast.error(error.message)
  });
}

export function useRestartIntoUpdate() {
  return useMutation({
    mutationFn: api.restartIntoUpdate,
    onError: (error) => toast.error(error.message)
  });
}
