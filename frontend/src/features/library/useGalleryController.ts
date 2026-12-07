import { useLocation } from '@tanstack/react-router';
import { useCallback, useEffect } from 'react';
import { toast } from 'sonner';

import type { GallerySort, GalleryViewProps } from './GalleryView';
import { useDuplicateGroups } from './useDuplicateGroups';
import { useGalleryList } from './useGalleryList';
import { useGalleryQuery } from './useGalleryQuery';
import { useLoadMoreSentinel } from './useLoadMoreSentinel';

import { api, type BooruSite, type DeviceProfile, type FileItem } from '@/api';
import { useOpenPostOverGallery } from '@/features/explore/useOpenBooruPost';
import { useTagSearchBox } from '@/features/explore/useTagSearchBox';
import { STAR_COOLDOWN_MS } from '@/features/file-detail/star';
import { useBooruSites } from '@/hooks/booru-sites';
import { useExtraSettings } from '@/hooks/settings';
import { makeRandomSeed } from '@/stores/galleryUiStore';

export type GalleryControllerInput = {
  /** Local device profile; null before the core is ready. */
  authUser: DeviceProfile | null;
};

export type GalleryControllerOutput = {
  /**
   * Props for <GalleryView /> minus `onFileOpen`, which the route owns (it
   * also drives URL navigation). Spread directly onto the component.
   */
  viewProps: Omit<GalleryViewProps, 'onFileOpen'>;
  galleryCountText: string;

  // --- cross-feature coordination pieces ---

  /** Current gallery file list (for file-detail to compute prev/next) */
  galleryFiles: FileItem[];

  /** Whether there are more pages to load */
  galleryHasMore: boolean;

  /**
   * Returns the index of `id` inside the current gallery file list.
   * Returns -1 if not found.
   */
  selectedFileIndex: (id: string) => number;

  /**
   * Returns the file `delta` positions away from `currentId`, if there is one.
   * Loads the next page first when delta > 0 and that file is not loaded.
   * Open the file it returns: `galleryFiles` has the new page only after the next render.
   */
  goRelative: (currentId: string, delta: number) => Promise<FileItem | undefined>;

  /** Reload gallery from page 0, keeping cached data visible while loading */
  reloadGallery: (options?: { preserveOrder?: boolean }) => Promise<void>;
  /** Asks the server again for every loaded file; `keepPlace` keeps their order. */
  refreshGallery: (keepPlace: boolean) => Promise<void>;
  /** Shows the newest files first, where files the person just added are. */
  showNewest: () => Promise<void>;

  /**
   * Patch a file in place (stars, cooldown, whether its original is here)
   * without a full refetch. Also updates the hand-rolled cache.
   */
  updateFile: (fileId: string, patch: Partial<FileItem> | ((file: FileItem) => Partial<FileItem>)) => void;

  /**
   * Hides a file everywhere in the gallery without a full refetch. Call
   * `restoreFileToGallery` when its delete is undone or fails, or `markDeleteSent` once sent.
   */
  removeFileFromGallery: (fileId: string) => void;
  markDeleteSent: (fileId: string) => void;
  restoreFileToGallery: (fileId: string) => void;
};

// One empty list for every render: a new one would restack and re-render every card.
const NO_SITES: BooruSite[] = [];

export function useGalleryController(
  input: GalleryControllerInput
): GalleryControllerOutput {
  const { authUser } = input;

  const { starsEnabled, maxGridColumns } = useExtraSettings();
  const sourceSites = useBooruSites({ enabled: !!authUser }).data ?? NO_SITES;
  const query = useGalleryQuery();
  const {
    cacheKey,
    request,
    location: galleryLocation,
    sort: gallerySort,
    setSort: setGallerySort,
    setRandomSeed
  } = query;

  const {
    galleryFiles,
    galleryTotal,
    galleryHasMore,
    galleryFilesLocation,
    galleryPageState,
    loadGalleryPage,
    reopen,
    forgetKept,
    goRelative,
    updateFile,
    selectedFileIndex,
    removeFileFromGallery,
    restoreFileToGallery,
    markDeleteSent
  } = useGalleryList({ request, cacheKey, galleryLocation });
  const onGalleryRoute = useLocation({
    select: (state) => state.pathname === '/app/gallery'
  });
  // Stacking needs the duplicate scan, which a core without duplicate matching does not offer.
  const duplicates = useDuplicateGroups(
    authUser?.capabilities?.duplicates === false ? undefined : authUser?.id,
    onGalleryRoute,
    galleryFiles.length > 0
  );
  const resetDuplicates = duplicates.reset;

  const galleryCountText = `${galleryTotal || galleryFiles.length}`;

  // -------------------------------------------------------------------------
  // Effects
  // -------------------------------------------------------------------------

  const applyTagSearch = useTagSearchBox({
    input: query.tagInput,
    query: query.tagQuery,
    setInput: query.setTagInput,
    setQuery: query.setTagQuery,
    openPost: useOpenPostOverGallery()
  });

  // Drop the page cache when the media filter changes. The cache is keyed by
  // filter combination, so without this every toggle leaves its old entry
  // behind and the Map grows unbounded over a long session.
  useEffect(() => {
    forgetKept();
  }, [forgetKept, query.filterKey]);

  // The controller outlives the gallery page, so arriving on it is what
  // refetches: files added meanwhile (a favorite, a sync) show up on return.
  useEffect(() => {
    if (!authUser) return;
    if (!onGalleryRoute) return;
    // The blacklist decides what the query excludes, so fetching before it
    // lands would paint a page of files it exists to hide.
    if (!query.ready) return;
    reopen();
  }, [authUser, onGalleryRoute, query.ready, reopen]);

  const loadNextPage = useCallback(() => void loadGalleryPage(), [loadGalleryPage]);
  const galleryLoadMoreRef = useLoadMoreSentinel(onGalleryRoute && galleryHasMore, loadNextPage);

  // "Most stars" disappears with the stars, so a stored preference for it
  // has to fall back to something that still exists.
  useEffect(() => {
    if (!starsEnabled && gallerySort === 'rated') {
      setGallerySort('mtime_desc');
    }
  }, [gallerySort, setGallerySort, starsEnabled]);

  // -------------------------------------------------------------------------
  // Handlers
  // -------------------------------------------------------------------------

  /** Apply a new sort, generate a fresh random seed if needed, persist to localStorage */
  const applyGallerySort = useCallback(
    (sort: GallerySort) => {
      if (sort === 'random') {
        // A new seed is a new order, so the pages cached under the old one
        // are unreachable from here on. Dropping them is what keeps the
        // cache from growing by a whole library every time Random is picked.
        forgetKept();
        setRandomSeed(makeRandomSeed());
      }
      setGallerySort(sort);
    },
    [forgetKept, setRandomSeed, setGallerySort]
  );

  const starFile = useCallback(async (fileId: string) => {
    const star = await api.starFile(fileId);
    updateFile(fileId, star);
  }, [updateFile]);

  const onGiveStar = useCallback(async (fileId: string) => {
    // Shown at once: the core can take seconds to answer while a sync writes to the library.
    updateFile(fileId, (file) => ({
      stars: file.stars + 1,
      nextStarAt: new Date(Date.now() + STAR_COOLDOWN_MS).toISOString()
    }));
    try {
      await starFile(fileId);
    } catch (err) {
      // A refused star says what the file has: a star given on another device, for example.
      const refused = (err as { star?: Pick<FileItem, 'stars' | 'nextStarAt'> }).star;
      updateFile(fileId, refused ?? ((file) => ({ stars: file.stars - 1, nextStarAt: null })));
      toast.error(`Could not give a star: ${(err as Error).message}`);
    }
  }, [starFile, updateFile]);

  const reloadGallery = useCallback(async (options: { preserveOrder?: boolean } = {}) => {
    resetDuplicates();
    await loadGalleryPage({ reset: true, ...options });
  }, [loadGalleryPage, resetDuplicates]);

  // Not reloadGallery: dropping the duplicate groups each time would ask for a
  // new scan of the library per file a sync adds.
  const refreshGallery = useCallback(
    (keepPlace: boolean) => loadGalleryPage({ reset: true, preserveOrder: keepPlace }),
    [loadGalleryPage]
  );

  // Any other order puts a new file out of sight: after the loaded ones, or among them.
  const showNewest = useCallback(async () => {
    if (gallerySort === 'mtime_desc') await reloadGallery();
    else applyGallerySort('mtime_desc');
  }, [applyGallerySort, gallerySort, reloadGallery]);

  // -------------------------------------------------------------------------
  // Assemble GalleryViewProps
  // -------------------------------------------------------------------------

  const viewProps: Omit<GalleryViewProps, 'onFileOpen'> = {
    // state
    galleryFiles,
    duplicateGroups: duplicates.groups,
    duplicateScanError: duplicates.error,
    sourceSites,
    galleryHasMore,
    galleryLocation,
    galleryFilesLocation,
    galleryPageState,
    gallerySort,
    starsEnabled,
    maxGridColumns,
    galleryFilters: query.filters,
    galleryTagInput: query.tagInput,
    // refs
    galleryLoadMoreRef,
    // callbacks
    onTagInputChange: query.setTagInput,
    onTagSearchNow: (value) => {
      query.setTagInput(value);
      applyTagSearch(value);
    },
    onFilterChange: (patch) => query.setFilters((prev) => ({ ...prev, ...patch })),
    onSortChange: applyGallerySort,
    onGiveStar,
    onStarFile: starFile,
    onFileDeleted: (fileId) => {
      removeFileFromGallery(fileId);
      markDeleteSent(fileId);
    },
    onLoadMore: loadNextPage
  };

  return {
    viewProps,
    galleryCountText,
    galleryFiles,
    galleryHasMore,
    selectedFileIndex,
    goRelative,
    reloadGallery,
    refreshGallery,
    showNewest,
    updateFile,
    removeFileFromGallery,
    markDeleteSent,
    restoreFileToGallery
  };
}
