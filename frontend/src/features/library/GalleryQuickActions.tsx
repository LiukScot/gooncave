import { FolderOpen, ImagePlus, RefreshCw } from 'lucide-react';

import type { GalleryFavoritesSync } from './GalleryView';

import type { QuickActions } from '@/stores/appearanceStore';

type Quick = QuickActions['gallery'];

const OFFLINE_SYNC = 'Offline: syncing favorites needs a connection';

const syncSpin = (sync: GalleryFavoritesSync, online: boolean) =>
  sync.running && online ? 'animate-spin motion-reduce:animate-none' : undefined;

/**
 * The search panel's pills: sync, add files and open folder, minus the one Appearance puts on the
 * lens. Plain functions rather than components: SearchPanel leaves the slot out when it is undefined.
 */
export function galleryPanelActions({
  favoritesSync,
  quick,
  online,
  onAddFiles,
  openFolderRoot,
  pickFiles
}: {
  favoritesSync: GalleryFavoritesSync | undefined;
  quick: Quick;
  online: boolean;
  onAddFiles: ((files: File[]) => void) | undefined;
  openFolderRoot: string | undefined;
  pickFiles: () => void;
}) {
  const sync = favoritesSync && quick !== 'sync' ? favoritesSync : null;
  const add = Boolean(onAddFiles) && quick !== 'add';
  if (!sync && !add && !openFolderRoot) return undefined;
  return (close: () => void) => (
    <div className="panel-pills">
      {sync ? (
        <button
          className="btn btn-outline-light panel-pill"
          type="button"
          onClick={sync.onSync}
          disabled={sync.running || !online}
          aria-busy={sync.running && online}
          aria-label={online ? undefined : OFFLINE_SYNC}
        >
          <RefreshCw className={syncSpin(sync, online)} aria-hidden="true" />
          {!online ? 'Offline' : sync.running ? 'Syncing favorites…' : 'Sync favorites'}
        </button>
      ) : null}
      {add ? (
        <button
          className="btn btn-outline-light panel-pill"
          type="button"
          onClick={() => {
            close();
            pickFiles();
          }}
        >
          <ImagePlus aria-hidden="true" />
          Add files
        </button>
      ) : null}
      {openFolderRoot ? (
        // The desktop window opens this link in the file manager (desktop/electron/links.js).
        <a className="btn btn-outline-light panel-pill" href={`/open-folder?path=${encodeURIComponent(openFolderRoot)}`}>
          <FolderOpen aria-hidden="true" />
          Open folder
        </a>
      ) : null}
    </div>
  );
}

/** The one action Appearance puts on the search lens: add files or sync favorites. */
export function galleryFloatingAction({
  favoritesSync,
  quick,
  online,
  onAddFiles,
  pickFiles
}: {
  favoritesSync: GalleryFavoritesSync | undefined;
  quick: Quick;
  online: boolean;
  onAddFiles: ((files: File[]) => void) | undefined;
  pickFiles: () => void;
}) {
  if (onAddFiles && quick === 'add') {
    return (
      <button className="search-lens-action" type="button" aria-label="Add files" title="Add files" onClick={pickFiles}>
        <ImagePlus aria-hidden="true" />
      </button>
    );
  }
  if (!favoritesSync || quick !== 'sync') return undefined;
  return (
    <button
      className="search-lens-action"
      type="button"
      aria-label={!online ? OFFLINE_SYNC : favoritesSync.running ? 'Syncing favorites…' : 'Sync favorites'}
      title={online ? 'Sync favorites' : OFFLINE_SYNC}
      onClick={favoritesSync.onSync}
      disabled={favoritesSync.running || !online}
      aria-busy={favoritesSync.running && online}
    >
      <RefreshCw className={syncSpin(favoritesSync, online)} aria-hidden="true" />
    </button>
  );
}
