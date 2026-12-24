import type { AppUpdate, UpdateInstall } from '@/api';
import { useInstallUpdate, useRestartIntoUpdate } from '@/hooks/appUpdate';

const PROBLEMS = {
  failed: 'The update did not install.',
  notReadyYet: 'The Linux package is not out yet. Try again in a while.'
};

/** How the install goes once it has started, with what the person can do next. */
export function UpdateStatus({ update, install }: {
  update: AppUpdate;
  install: Exclude<UpdateInstall, { state: 'idle' }>;
}) {
  const start = useInstallUpdate();
  const restart = useRestartIntoUpdate();
  if (install.state === 'installing') {
    return (
      <div className="update-status" role="status">
        <span>Updating: {install.percent}%</span>
        <progress className="progress" max={100} value={install.percent} aria-label="Update progress" />
      </div>
    );
  }
  if (install.state === 'ready') {
    return (
      <div className="update-status" role="status">
        <span>Restart to use the version installed by Flatpak.</span>
        <button className="btn btn-primary btn-sm" type="button"
          disabled={restart.isPending || restart.isSuccess} onClick={() => restart.mutate()}>
          Restart
        </button>
      </div>
    );
  }
  return (
    <div className="update-status" role="status">
      <span>{PROBLEMS[install.state]}</span>
      <div className="flex flex-wrap gap-2">
        <button className="btn btn-primary btn-sm" type="button"
          disabled={start.isPending} onClick={() => start.mutate()}>
          Try again
        </button>
        <a className="btn btn-outline-light btn-sm" href={update.url} target="_blank" rel="noreferrer noopener">
          Open releases
        </a>
      </div>
    </div>
  );
}
