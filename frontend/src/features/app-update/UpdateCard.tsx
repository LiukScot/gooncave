import { X } from 'lucide-react';
import { useLayoutEffect, useState } from 'react';

import { useUpdateNoticeStore } from './updateNoticeStore';
import { UpdateStatus } from './UpdateStatus';

import { useAppUpdate, useUpdateInstall, versionName } from '@/hooks/appUpdate';

/** Above this the page has not been scrolled: the card can enter without moving what is being read. */
const PAGE_TOP_PX = 24;

/**
 * Says that a new version is out until it is closed. The side menu shows it on a wide screen, the
 * top of the page on a narrow one (`place`; app.css hides the other).
 */
export function UpdateCard({ place }: { place: 'menu' | 'page' }) {
  const update = useAppUpdate().data;
  const install = useUpdateInstall().data;
  const { closedVersion, close, setNotesOpen } = useUpdateNoticeStore();
  const version = update?.newer ? update.latest : null;
  const wanted = version !== null && version !== closedVersion;
  const [entered, setEntered] = useState(place === 'menu');
  useLayoutEffect(() => {
    if (wanted && window.scrollY < PAGE_TOP_PX) setEntered(true);
  }, [wanted]);

  if (!update || version === null || !wanted || !entered) return null;
  const name = versionName(version);
  return (
    <section className={`update-card is-in-${place}`} aria-label="New version">
      <div className="update-card-head">
        <strong>{name} is out</strong>
        <button type="button" aria-label={`Close the notice about ${name}`} onClick={() => close(version)}>
          <X aria-hidden="true" />
        </button>
      </div>
      {install && install.state !== 'idle' ? (
        <UpdateStatus update={update} install={install} />
      ) : (
        <>
          <span className="text-muted-foreground">You have {update.current}</span>
          <button className="btn btn-primary btn-sm" type="button" onClick={() => setNotesOpen(true)}>
            What&apos;s new
          </button>
        </>
      )}
    </section>
  );
}
