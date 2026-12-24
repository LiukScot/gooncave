import { create } from 'zustand';

const STORAGE_KEY = 'gooncave:update-notice-closed';

const readClosed = (): string | null => {
  try {
    return window.localStorage.getItem(STORAGE_KEY);
  } catch (error) {
    // Storage blocked: the choice lasts until the app closes.
    console.warn('Could not read which update notice was closed', error);
    return null;
  }
};

export const useUpdateNoticeStore = create<{
  /** The version whose notice was closed on this device; a newer one shows it again. */
  closedVersion: string | null;
  close: (version: string) => void;
  /** Whether the window with the release notes is open. */
  notesOpen: boolean;
  setNotesOpen: (open: boolean) => void;
}>((set) => ({
  closedVersion: readClosed(),
  close: (version) => {
    set({ closedVersion: version });
    try {
      window.localStorage.setItem(STORAGE_KEY, version);
    } catch (error) {
      console.warn('Could not save which update notice was closed', error);
    }
  },
  notesOpen: false,
  setNotesOpen: (open) => set({ notesOpen: open })
}));
