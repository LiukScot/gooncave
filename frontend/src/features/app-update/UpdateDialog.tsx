import { ReleaseNotes } from './ReleaseNotes';
import { useUpdateNoticeStore } from './updateNoticeStore';
import { UpdateStatus } from './UpdateStatus';

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/components/ui/dialog';
import { useAppUpdate, useInstallUpdate, useUpdateInstall, versionName } from '@/hooks/appUpdate';

/** What changed in the new version, and the button that installs it or opens its page. */
export function UpdateDialog() {
  const update = useAppUpdate().data;
  const install = useUpdateInstall().data;
  const start = useInstallUpdate();
  const { notesOpen, setNotesOpen } = useUpdateNoticeStore();
  if (!update?.newer || update.latest === null) return null;
  return (
    <Dialog open={notesOpen} onOpenChange={setNotesOpen}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>GoonCave {versionName(update.latest)} is out</DialogTitle>
          <DialogDescription>You have {update.current}</DialogDescription>
        </DialogHeader>
        {/* Focusable so the keyboard can scroll notes longer than the window. */}
        <div className="release-notes" role="region" aria-label="What's new" tabIndex={0}>
          {update.notes.trim() ? <ReleaseNotes text={update.notes} /> : <p>This version has no notes.</p>}
        </div>
        {install && install.state !== 'idle' ? (
          <UpdateStatus update={update} install={install} />
        ) : (
          <DialogFooter>
            <button className="btn btn-outline-light" type="button" onClick={() => setNotesOpen(false)}>
              Not now
            </button>
            {update.installs ? (
              <button className="btn btn-primary" type="button" disabled={start.isPending} onClick={() => start.mutate()}>
                Update
              </button>
            ) : (
              <a className="btn btn-primary" href={update.url} target="_blank" rel="noreferrer noopener">
                Open releases
              </a>
            )}
          </DialogFooter>
        )}
      </DialogContent>
    </Dialog>
  );
}
