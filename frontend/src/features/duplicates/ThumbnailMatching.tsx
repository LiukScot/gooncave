import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';

import { api } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { queryKeys } from '@/lib/query-keys';
import { useErrorToast } from '@/lib/useErrorToast';

/**
 * Matching reads each original, so a picture whose original is not on this device is left out.
 * This lets the person match those pictures through their thumbnails after a warning, and, on a
 * device that frees files, points to keeping every file instead.
 */
export function ThumbnailMatching({ freesFiles }: { freesFiles: boolean }) {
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
    <div className="duplicate-thumbnails">
      <div className="list-group">
        <div className="list-group-item flex items-center gap-3">
          <label className="flex-1 min-w-0" htmlFor="duplicates-thumbnails">Match by thumbnail</label>
          <span className="form-check form-switch m-0">
            <input className="form-check-input" type="checkbox" role="switch" id="duplicates-thumbnails" name="duplicates-thumbnails"
              aria-describedby="duplicates-thumbnails-note" checked={enabled} disabled={!setting.data || update.isPending}
              onChange={() => void toggle()} />
          </span>
        </div>
      </div>
      <p id="duplicates-thumbnails-note" className="duplicate-note">
        Thumbnails let this device match pictures it doesn't keep, but similar pictures can be taken for copies.
        {freesFiles ? (
          <>
            {' '}
            <Link to="/app/settings/sync" hash="originals-keep-all">Keep every file ›</Link>
          </>
        ) : null}
      </p>
      {setting.isError ? (
        <p className="text-destructive text-sm" role="alert">
          This setting could not be loaded: {setting.error.message}{' '}
          <button className="btn btn-link btn-sm p-0 align-baseline" type="button" disabled={setting.isFetching}
            onClick={() => void setting.refetch()}>Load it again</button>
        </p>
      ) : null}
    </div>
  );
}
