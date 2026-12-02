import { useEffect } from 'react';

import { api, type FileItem } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * While a Gallery file is open, lets another view open a library file beside it in the same
 * detail view: from the files loaded in the grid, or asked of the library otherwise. Opening
 * one resolves to false when the file is gone.
 */
export function useOpenLibraryAside({
  enabled,
  galleryFiles,
  markAside,
  openFile
}: {
  /** On the Gallery with a file open. */
  enabled: boolean;
  galleryFiles: FileItem[];
  markAside: (fileId: string) => void;
  openFile: (file: FileItem) => void;
}): void {
  const setOpenLibraryAside = useExploreUiStore((state) => state.setOpenLibraryAside);
  useEffect(() => {
    if (!enabled) {
      setOpenLibraryAside(null);
      return;
    }
    setOpenLibraryAside(async (fileId) => {
      const file = galleryFiles.find((item) => item.id === fileId) ?? (await api.getFile(fileId));
      if (!file) return false;
      markAside(file.id);
      openFile(file);
      return true;
    });
    return () => setOpenLibraryAside(null);
  }, [enabled, galleryFiles, markAside, openFile, setOpenLibraryAside]);
}
