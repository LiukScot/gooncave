import { useLocation } from '@tanstack/react-router';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';

import { fetchGalleryFiles, fillToDepth, type GalleryRequest } from './galleryFetch';
import { EMPTY_LIST, nextGalleryList, withoutFiles, type GalleryList } from './galleryList';
import { pageWindow, rememberGalleryList } from './galleryPaging';
import type {
  FetchState,
  GallerySort,
  GalleryViewProps
} from './GalleryView';
import { useDuplicateGroups } from './useDuplicateGroups';
import { useGalleryQuery } from './useGalleryQuery';
import { useHiddenFiles } from './useHiddenFiles';
import { useLoadMoreSentinel } from './useLoadMoreSentinel';

import { api, type BooruSite, type DeviceProfile, type FileItem } from '@/api';
import { useOpenPostOverGallery } from '@/features/explore/useOpenBooruPost';
import { useTagSearchBox } from '@/features/explore/useTagSearchBox';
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
  updateFile: (fileId: string, patch: Partial<FileItem>) => void;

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

  const [galleryList, setGalleryList] = useState(EMPTY_LIST);
  /** Lists already loaded, by buildGalleryCacheKey; new ones go through rememberGalleryList. */
  const galleryCacheRef = useRef(new Map<string, GalleryList>());
  const dropFromLists = useCallback((sent: ReadonlySet<string>) => {
    for (const [key, kept] of galleryCacheRef.current) {
      galleryCacheRef.current.set(key, withoutFiles(kept, sent));
    }
    setGalleryList((list) => withoutFiles(list, sent));
  }, []);
  const {
    hiddenFiles,
    hiddenFilesRef,
    dropSentDeletes,
    hideFile: removeFileFromGallery,
    restoreFile: restoreFileToGallery,
    markDeleteSent
  } = useHiddenFiles(dropFromLists);
  const {
    files: galleryFiles,
    total: galleryTotal,
    hasMore: galleryHasMore
  } = useMemo(() => withoutFiles(galleryList, hiddenFiles), [galleryList, hiddenFiles]);
  const [galleryPageState, setGalleryPageState] = useState<FetchState>({
    loading: false,
    error: null
  });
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

  /** Stable closure refs for the callbacks below (avoids stale closures) */
  const galleryFilesRef = useRef<FileItem[]>([]);
  const galleryListRef = useRef(EMPTY_LIST);
  /** Boolean lock — prevents parallel page loads */
  const galleryLoadingRef = useRef(false);
  /** Tracks in-flight fetch: id for stale-response detection, controller to abort */
  const galleryRequestRef = useRef<{
    id: number;
    controller: AbortController | null;
  }>({ id: 0, controller: null });

  const [galleryFilesLocation, setGalleryFilesLocation] = useState(galleryLocation);
  const lastLocationRef = useRef(galleryLocation);

  const galleryCountText = `${galleryTotal || galleryFiles.length}`;

  useEffect(() => {
    galleryFilesRef.current = galleryFiles;
  }, [galleryFiles]);

  useEffect(() => {
    galleryListRef.current = galleryList;
  }, [galleryList]);

  /**
   * The list a next page goes after. Away from the gallery a filter change drops the kept
   * lists without loading another, so it is then the one on screen.
   */
  const loadedList = useCallback(
    () => galleryCacheRef.current.get(cacheKey) ?? galleryListRef.current,
    [cacheKey]
  );

  const loadGalleryPage = useCallback(
    async (options: { reset?: boolean; preserveOrder?: boolean } = {}) => {
      if (galleryLoadingRef.current && !options.reset) return;
      if (options.reset) galleryRequestRef.current.controller?.abort();
      const requestId = galleryRequestRef.current.id + 1;
      const controller = new AbortController();
      galleryRequestRef.current = { id: requestId, controller };
      dropSentDeletes();
      if (!request) {
        galleryLoadingRef.current = false;
        setGalleryList(EMPTY_LIST);
        setGalleryFilesLocation(galleryLocation);
        setGalleryPageState({ loading: false, error: null });
        return;
      }
      galleryLoadingRef.current = true;
      const cached = galleryCacheRef.current.get(cacheKey);
      if (options.reset && cached) setGalleryList(cached);
      const { offset, limit } = pageWindow(Boolean(options.reset), {
        cachedOffset: cached?.offset ?? 0,
        loadedOffset: loadedList().offset,
        hidden: hiddenFilesRef.current.size
      });
      setGalleryPageState({ loading: true, error: null });
      const pageRequest: GalleryRequest = { ...request, signal: controller.signal };
      const isCurrent = () => requestId === galleryRequestRef.current.id;
      try {
        const data = await fetchGalleryFiles(pageRequest, limit, offset);
        if (!isCurrent()) return;
        const nextFiles = data.files;
        const total = data.total ?? nextFiles.length;
        if (options.preserveOrder && cached) {
          const depth = Math.min(total, cached.offset + Math.max(0, total - cached.total));
          if (!(await fillToDepth(pageRequest, nextFiles, depth, isCurrent))) return;
        }
        // Read again: a star given while the page loaded changed the kept list.
        const list = nextGalleryList({
          base: options.reset ? EMPTY_LIST : loadedList(),
          fresh: nextFiles,
          total,
          keepOrderOf: options.reset && options.preserveOrder ? cached ?? null : null,
          hidden: hiddenFilesRef.current.size
        });
        setGalleryList(list);
        setGalleryFilesLocation(galleryLocation);
        rememberGalleryList(galleryCacheRef.current, cacheKey, list);
        setGalleryPageState({ loading: false, error: null });
      } catch (err) {
        if (!isCurrent()) return;
        const aborted = (err as Error).name === 'AbortError';
        setGalleryPageState({ loading: false, error: aborted ? null : (err as Error).message });
      } finally {
        if (isCurrent()) galleryLoadingRef.current = false;
      }
    },
    [cacheKey, dropSentDeletes, hiddenFilesRef, galleryLocation, loadedList, request]
  );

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
    galleryCacheRef.current.clear();
  }, [query.filterKey]);

  // The controller outlives the gallery page, so arriving on it is what
  // refetches: files added meanwhile (a favorite, a sync) show up on return.
  useEffect(() => {
    if (!authUser) return;
    if (!onGalleryRoute) return;
    // The blacklist decides what the query excludes, so fetching before it
    // lands would paint a page of files it exists to hide.
    if (!query.ready) return;
    const cached = galleryCacheRef.current.get(cacheKey);
    if (cached) setGalleryList(cached);
    else if (lastLocationRef.current === galleryLocation) setGalleryList(EMPTY_LIST);
    // Between all files and the ones on this device the old list stays until the
    // new one arrives: emptying it would drop the reader to the top of the page,
    // and the masonry needs it to find their file in the new list.
    lastLocationRef.current = galleryLocation;
    void loadGalleryPage({ reset: true });
  }, [
    authUser,
    onGalleryRoute,
    query.ready,
    cacheKey,
    galleryLocation,
    loadGalleryPage
  ]);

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
        galleryCacheRef.current.clear();
        setRandomSeed(makeRandomSeed());
      }
      setGallerySort(sort);
    },
    [setRandomSeed, setGallerySort]
  );

  const goRelative = useCallback(
    async (currentId: string, delta: number) => {
      const idx = galleryFilesRef.current.findIndex((f) => f.id === currentId);
      if (idx === -1) return undefined;
      const next = galleryFilesRef.current[idx + delta];
      if (next || delta < 0 || !galleryHasMore) return next;
      await loadGalleryPage();
      const { files } = withoutFiles(loadedList(), hiddenFilesRef.current);
      const loadedIdx = files.findIndex((f) => f.id === currentId);
      return loadedIdx === -1 ? undefined : files[loadedIdx + delta];
    },
    [galleryHasMore, hiddenFilesRef, loadGalleryPage, loadedList]
  );

  /** Patch a file in the gallery list and in every kept list, no refetch */
  const updateFile = useCallback(
    (fileId: string, update: Partial<FileItem>) => {
      const patch = (file: FileItem) =>
        file.id === fileId ? { ...file, ...update } : file;
      setGalleryList((list) => ({ ...list, files: list.files.map(patch) }));
      for (const [key, kept] of galleryCacheRef.current) {
        galleryCacheRef.current.set(key, { ...kept, files: kept.files.map(patch) });
      }
    },
    []
  );

  const starFile = useCallback(async (fileId: string) => {
    const star = await api.starFile(fileId);
    updateFile(fileId, star);
  }, [updateFile]);

  const onGiveStar = useCallback(async (fileId: string) => {
    try {
      await starFile(fileId);
    } catch (err) {
      toast.error(`Could not give a star: ${(err as Error).message}`);
    }
  }, [starFile]);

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

  const selectedFileIndex = useCallback(
    (id: string) => galleryFilesRef.current.findIndex((file) => file.id === id),
    []
  );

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
