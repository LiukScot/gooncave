import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ImageDown } from 'lucide-react';

import { api } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { queryKeys } from '@/lib/query-keys';
import { useErrorToast } from '@/lib/useErrorToast';

/**
 * Matching reads each original, so a picture whose original is not on this device is left out.
 * This says so, and lets the person match those pictures through their thumbnails after a warning.
 */
export function ThumbnailMatching() {
  const client = useQueryClient();
  const confirm = useConfirm();
  const setting = useQuery({ queryKey: queryKeys.duplicates.thumbnails(), queryFn: api.getDuplicateThumbnails });
  const update = useMutation({
    mutationFn: api.updateDuplicateThumbnails,
    onSuccess: (value) => {
      client.setQueryData(queryKeys.duplicates.thumbnails(), value);
      // The core queued a run of the policy with the new setting.
      void client.invalidateQueries({ queryKey: queryKeys.duplicates.policyStatus() });
    }
  });
  useErrorToast(update.error);
  const enabled = setting.data?.enabled ?? false;

  const toggle = async () => {
    if (!enabled && !(await confirm(
      'Thumbnails are small, so two different pictures can be taken for copies. Pictures matched this way are stacked in the Library, but the option below never deletes them or changes their favorites.',
      { title: 'Match pictures by their thumbnails?', confirmLabel: 'Use thumbnails' }
    ))) return;
    update.mutate(!enabled);
  };

  return (
    <div className="list-group mb-4">
      <div className="list-group-item flex items-center gap-3">
        <ImageDown className="size-5 text-muted-foreground shrink-0" aria-hidden="true" />
        <span className="flex-1 min-w-0">
          <label className="block font-medium" htmlFor="duplicates-thumbnails">Match pictures not on this device</label>
          <span className="block text-muted-foreground text-xs">
            Compares their thumbnails instead of the originals. Videos are still left out.
          </span>
          {setting.isError ? (
            <span className="block text-destructive text-xs" role="alert">
              This setting could not be loaded: {setting.error.message}{' '}
              <button className="btn btn-link btn-sm p-0 align-baseline" type="button" disabled={setting.isFetching}
                onClick={() => void setting.refetch()}>Load it again</button>
            </span>
          ) : null}
        </span>
        <input className="form-check-input shrink-0" type="checkbox" id="duplicates-thumbnails" name="duplicates-thumbnails"
          checked={enabled} disabled={!setting.data || update.isPending}
          onChange={() => void toggle()} />
      </div>
    </div>
  );
}
