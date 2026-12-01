import { useLocation } from '@tanstack/react-router';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';

import { needsDuplicateRescan } from './galleryDuplicateStacks';
import { GALLERY_MAX_LIMIT, GALLERY_PAGE_SIZE, mergeGalleryRefresh, rememberGalleryList, resetFetchLimit } from './galleryPaging';
import type {
  FetchState,
  GallerySort,
  GalleryViewProps
} from './GalleryView';
import { TAG_SEARCH_DELAY_MS } from './tagInputTokens';

import { api, type BooruSite, type DeviceProfile, type DuplicateGroup, type FileItem } from '@/api';
import { useOpenPostOverGallery } from '@/features/explore/useOpenBooruPost';
import { useOpenPostLink } from '@/features/explore/useOpenPostLink';
import { applyBlacklistToQuery } from '@/features/settings/blacklist';
import { useBooruSites } from '@/hooks/booru-sites';
import { useBlacklistSettings, useExtraSettings } from '@/hooks/settings';
import { useOnline } from '@/lib/online';
import { makeRandomSeed, useGalleryUiStore } from '@/stores/galleryUiStore';

// ---------------------------------------------------------------------------
// Constants & helpers (verbatim from App.tsx)
// ---------------------------------------------------------------------------

type GalleryCacheKeyOptions = {
  sort: GallerySort;
  tagQuery: string;
  randomSeed: string;
  filterKey: string;
};

/** A list as the server gave it. Files hidden after a delete stay in it, so undo needs no refetch. */
type GalleryList = { files: FileItem[]; total: number; offset: number; hasMore: boolean };

const EMPTY_LIST: GalleryList = { files: [], total: 0, offset: 0, hasMore: false };

const withoutFiles = (list: GalleryList, gone: ReadonlySet<string>): GalleryList => {
  const files = list.files.filter((file) => !gone.has(file.id));
  const removed = list.files.length - files.length;
  return { ...list, files, total: list.total - removed, offset: list.offset - removed };
};

/**
 * A random order is as cacheable as any other because the seed is part of
 * the key: a new seed is a different key, never a stale hit. Skipping the
 * cache here meant every return from the detail view refetched page 1 alone
 * and threw away everything scrolled past it (issue #304).
 */
const buildGalleryCacheKey = ({
  sort,
  tagQuery,
  randomSeed,
  filterKey
}: GalleryCacheKeyOptions): string => {
  return sort === 'random'
    ? `${sort}:${tagQuery}:${randomSeed}:${filterKey}`
    : `${sort}:${tagQuery}:${filterKey}`;
};

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Hook
// ---------------------------------------------------------------------------

// One empty list for every render: a new one would restack and re-render every card.
const NO_SITES: BooruSite[] = [];

export function useGalleryController(
  input: GalleryControllerInput
): GalleryControllerOutput {
  const { authUser } = input;

  const { starsEnabled, maxGridColumns } = useExtraSettings();
  const sourceSites = useBooruSites({ enabled: !!authUser }).data ?? NO_SITES;
  const blacklist = useBlacklistSettings();

  // -------------------------------------------------------------------------
  // State
  // -------------------------------------------------------------------------

  const [galleryList, setGalleryList] = useState(EMPTY_LIST);
  // Files deleted with an undo still pending: the server lists them until the
  // delete is sent, so every list leaves them out only when it is shown.
  const [hiddenFiles, setHiddenFiles] = useState<ReadonlySet<string>>(() => new Set<string>());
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
  const [duplicateGroups, setDuplicateGroups] = useState<DuplicateGroup[] | null>(null);
  const [duplicateScanError, setDuplicateScanError] = useState<string | null>(null);
  // Stacking needs the duplicate scan, which a core without duplicate matching does not offer.
  const duplicateScanUserId =
    authUser?.capabilities?.duplicates === false ? undefined : authUser?.id;

  useEffect(() => {
    setDuplicateGroups(null);
    setDuplicateScanError(null);
  }, [duplicateScanUserId]);

  useEffect(() => {
    if (onGalleryRoute) return;
    setDuplicateGroups(null);
    setDuplicateScanError(null);
  }, [onGalleryRoute]);

  useEffect(() => {
    if (
      !duplicateScanUserId ||
      !onGalleryRoute ||
      galleryFiles.length === 0 ||
      duplicateGroups !== null
    ) return;
    setDuplicateScanError(null);
    let active = true;
    const fail = (error: unknown) => {
      if (active) setDuplicateScanError(error instanceof Error ? error.message : String(error));
    };
    void api.getDuplicateScanStatus().then((status) => {
      if (!active) return;
      // A rescan keeps the previous result, so its stacks hold until the new one is done.
      if (status.result) {
        setDuplicateGroups(status.result.groups);
        if (status.result.stats.comparisons >= 100_000) {
          setDuplicateScanError('Comparison limit reached; some visual copies may remain separate.');
        }
      } else {
        // Never hold the gallery behind work over the entire library. Applying
        // groups after cards are visible would also move the reader's current
        // position, so this run warms the result for the next gallery visit.
        setDuplicateGroups([]);
      }
      if (!needsDuplicateRescan(status)) return;
      void api.startDuplicateScan({
        intent: 'automatic',
        mediaType: 'ALL',
        maxComparisons: 100_000
      }).catch(fail);
    }).catch(fail);
    return () => {
      active = false;
    };
  }, [duplicateScanUserId, onGalleryRoute, galleryFiles.length, duplicateGroups]);
  const gallerySort = useGalleryUiStore((state) => state.gallerySort);
  const galleryFilters = useGalleryUiStore((state) => state.galleryFilters);
  const galleryRandomSeed = useGalleryUiStore(
    (state) => state.galleryRandomSeed
  );
  const galleryTagInput = useGalleryUiStore((state) => state.galleryTagInput);
  const galleryTagQuery = useGalleryUiStore((state) => state.galleryTagQuery);
  // The blacklist rides along inside the tag query rather than filtering the
  // results here: the server already knows how to exclude terms, and going
  // through the query keeps `total` and the page cache honest.
  const searchTagQuery = useMemo(
    () =>
      blacklist.applyToGallery
        ? applyBlacklistToQuery(galleryTagQuery, blacklist.tags)
        : galleryTagQuery,
    [blacklist.applyToGallery, blacklist.tags, galleryTagQuery]
  );

  const setGallerySort = useGalleryUiStore((state) => state.setGallerySort);
  const setGalleryFilters = useGalleryUiStore(
    (state) => state.setGalleryFilters
  );
  const setGalleryRandomSeed = useGalleryUiStore(
    (state) => state.setGalleryRandomSeed
  );
  const setGalleryTagInput = useGalleryUiStore(
    (state) => state.setGalleryTagInput
  );
  const setGalleryTagQuery = useGalleryUiStore(
    (state) => state.setGalleryTagQuery
  );

  // -------------------------------------------------------------------------
  // Refs
  // -------------------------------------------------------------------------

  /** `hiddenFiles` as a request in flight must see it. */
  const hiddenFilesRef = useRef(hiddenFiles);
  // Hidden files whose delete was sent. The next request is answered after it, so it lists such
  // a file only if it was restored from the trash, where a file keeps its id.
  const sentDeletesRef = useRef(new Set<string>());
  /** Lists already loaded, by buildGalleryCacheKey; new ones go through rememberGalleryList. */
  const galleryCacheRef = useRef(new Map<string, GalleryList>());

  const changeHidden = useCallback((change: (ids: Set<string>) => void) => {
    const next = new Set(hiddenFilesRef.current);
    change(next);
    hiddenFilesRef.current = next;
    setHiddenFiles(next);
  }, []);

  /** Drops the files whose delete was sent from every list, and stops hiding them. */
  const dropSentDeletes = useCallback(() => {
    const sent = sentDeletesRef.current;
    if (!sent.size) return;
    sentDeletesRef.current = new Set();
    for (const [key, kept] of galleryCacheRef.current) {
      galleryCacheRef.current.set(key, withoutFiles(kept, sent));
    }
    setGalleryList((list) => withoutFiles(list, sent));
    changeHidden((ids) => sent.forEach((id) => ids.delete(id)));
  }, [changeHidden]);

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

  /** IntersectionObserver sentinel for infinite scroll */
  const galleryLoadMoreRef = useRef<HTMLDivElement | null>(null);

  // -------------------------------------------------------------------------
  // Derived values
  // -------------------------------------------------------------------------

  const galleryMediaFilter =
    galleryFilters.photos && galleryFilters.videos
      ? 'ALL'
      : galleryFilters.photos
        ? 'IMAGE'
        : galleryFilters.videos
          ? 'VIDEO'
          : 'NONE';
  const online = useOnline();
  const galleryLocation = galleryFilters.downloaded || !online ? 'LOCAL' : undefined;
  const galleryFilterKey = `${galleryMediaFilter}:${galleryLocation ?? 'ALL'}`;
  const cacheKey = buildGalleryCacheKey({
    sort: gallerySort,
    tagQuery: searchTagQuery,
    randomSeed: galleryRandomSeed,
    filterKey: galleryFilterKey
  });
  const [galleryFilesLocation, setGalleryFilesLocation] = useState(galleryLocation);
  const lastLocationRef = useRef(galleryLocation);

  const galleryCountText = galleryTotal
    ? `${galleryTotal}`
    : `${galleryFiles.length}`;

  // -------------------------------------------------------------------------
  // Stable-closure sync effects (verbatim from App.tsx)
  // -------------------------------------------------------------------------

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

  // -------------------------------------------------------------------------
  // Core fetch — loadGalleryPage (verbatim from App.tsx)
  // -------------------------------------------------------------------------

  const loadGalleryPage = useCallback(
    async (options: { reset?: boolean; preserveOrder?: boolean } = {}) => {
      if (galleryLoadingRef.current && !options.reset) return;
      if (options.reset && galleryRequestRef.current.controller) {
        galleryRequestRef.current.controller.abort();
      }
      const requestId = galleryRequestRef.current.id + 1;
      const controller = new AbortController();
      galleryRequestRef.current = { id: requestId, controller };
      dropSentDeletes();
      // Photos and videos both off: the answer is known, and no request can ask for it.
      if (galleryMediaFilter === 'NONE') {
        galleryLoadingRef.current = false;
        setGalleryList(EMPTY_LIST);
        setGalleryFilesLocation(galleryLocation);
        setGalleryPageState({ loading: false, error: null });
        return;
      }
      galleryLoadingRef.current = true;
      const isRandom = gallerySort === 'random';
      const cached = galleryCacheRef.current.get(cacheKey);
      if (options.reset && cached) setGalleryList(cached);
      // The server may delete the hidden files before it answers, which moves the next page
      // back by as many places. Until then the page starts with files already loaded.
      const offset = options.reset
        ? 0
        : Math.max(0, loadedList().offset - hiddenFilesRef.current.size);
      // A reset over a cached list is a refresh of what the reader is already
      // looking at, so it asks back to the depth that list reached rather
      // than for a single page (issue #304).
      const limit = options.reset
        ? resetFetchLimit(cached?.offset ?? 0)
        : GALLERY_PAGE_SIZE;
      setGalleryPageState({ loading: true, error: null });
      try {
        const data = await api.getFiles(
          gallerySort,
          searchTagQuery,
          {
            limit,
            offset,
            seed: isRandom ? galleryRandomSeed : undefined,
            mediaType:
              galleryMediaFilter === 'ALL' ? undefined : galleryMediaFilter,
            location: galleryLocation,
            signal: controller.signal
          }
        );
        if (requestId !== galleryRequestRef.current.id) return;
        const nextFiles = data.files;
        const total = data.total ?? nextFiles.length;
        if (options.preserveOrder && cached) {
          const depth = Math.min(total, cached.offset + Math.max(0, total - cached.total));
          while (nextFiles.length < depth) {
            const page = await api.getFiles(gallerySort, searchTagQuery, {
              limit: Math.min(GALLERY_MAX_LIMIT, depth - nextFiles.length),
              offset: nextFiles.length,
              seed: isRandom ? galleryRandomSeed : undefined,
              mediaType: galleryMediaFilter === 'ALL' ? undefined : galleryMediaFilter,
              location: galleryLocation,
              signal: controller.signal
            });
            if (requestId !== galleryRequestRef.current.id) return;
            if (!page.files.length) break;
            nextFiles.push(...page.files);
          }
        }
        // Read again: a star given while the page loaded changed the kept list.
        const base = options.reset ? EMPTY_LIST : loadedList();
        const loadedIds = new Set(base.files.map((file) => file.id));
        const newFiles = nextFiles.filter((file) => !loadedIds.has(file.id));
        const nextOffset = base.offset + newFiles.length;
        const list: GalleryList = {
          files: options.reset && options.preserveOrder && cached
            ? mergeGalleryRefresh(cached.files, nextFiles)
            : [...base.files, ...newFiles],
          total,
          offset: nextOffset,
          hasMore: newFiles.length > 0 && nextOffset - hiddenFilesRef.current.size < total
        };
        setGalleryList(list);
        setGalleryFilesLocation(galleryLocation);
        rememberGalleryList(galleryCacheRef.current, cacheKey, list);
        setGalleryPageState({ loading: false, error: null });
      } catch (err) {
        if (requestId !== galleryRequestRef.current.id) return;
        if ((err as Error).name === 'AbortError') {
          setGalleryPageState({ loading: false, error: null });
          return;
        }
        setGalleryPageState({
          loading: false,
          error: (err as Error).message
        });
      } finally {
        if (requestId === galleryRequestRef.current.id) {
          galleryLoadingRef.current = false;
        }
      }
    },

    [
      cacheKey,
      dropSentDeletes,
      galleryLocation,
      galleryMediaFilter,
      galleryRandomSeed,
      gallerySort,
      loadedList,
      searchTagQuery
    ]
  );

  // -------------------------------------------------------------------------
  // Effects
  // -------------------------------------------------------------------------

  const openPostLink = useOpenPostLink(useOpenPostOverGallery());
  // A link to a post opens it rather than filtering the library, and the box goes back to the
  // current search so the link never becomes a filter.
  const applyTagSearch = useCallback(
    (value: string) => {
      const link = openPostLink(value);
      if (link === 'search') setGalleryTagQuery(value.trim());
      else if (link === 'opened') setGalleryTagInput(galleryTagQuery);
    },
    [galleryTagQuery, openPostLink, setGalleryTagInput, setGalleryTagQuery]
  );

  // Tag input → tagQuery once typing pauses (verbatim)
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const handle = window.setTimeout(() => {
      applyTagSearch(galleryTagInput);
    }, TAG_SEARCH_DELAY_MS);
    return () => window.clearTimeout(handle);
  }, [applyTagSearch, galleryTagInput]);

  // Drop the page cache when the media filter changes. The cache is keyed by
  // filter combination, so without this every toggle leaves its old entry
  // behind and the Map grows unbounded over a long session.
  useEffect(() => {
    galleryCacheRef.current.clear();
  }, [galleryFilterKey]);

  // The controller outlives the gallery page, so arriving on it is what
  // refetches: files added meanwhile (a favorite, a sync) show up on return.
  useEffect(() => {
    if (!authUser) return;
    if (!onGalleryRoute) return;
    // The blacklist decides what the query excludes, so fetching before it
    // lands would paint a page of files it exists to hide.
    if (!blacklist.loaded) return;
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
    blacklist.loaded,
    cacheKey,
    galleryLocation,
    loadGalleryPage
  ]);

  // Persist sort to localStorage (verbatim via applyGallerySort below)
  // The write happens inside the sort handler, not an effect, matching App.tsx.

  // IntersectionObserver — load-more sentinel (verbatim)
  useEffect(() => {
    if (!onGalleryRoute) return;
    if (!galleryHasMore) return;
    const target = galleryLoadMoreRef.current;
    if (!target) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) {
          void loadGalleryPage();
        }
      },
      { rootMargin: '400px' }
    );
    observer.observe(target);
    return () => observer.disconnect();
  }, [galleryHasMore, onGalleryRoute, loadGalleryPage]);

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
        setGalleryRandomSeed(makeRandomSeed());
      }
      setGallerySort(sort);
    },
    [setGalleryRandomSeed, setGallerySort]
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
    [galleryHasMore, loadGalleryPage, loadedList]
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

  const removeFileFromGallery = useCallback(
    (fileId: string) => {
      // Restored from the trash since an earlier delete was sent, and now deleted again.
      sentDeletesRef.current.delete(fileId);
      changeHidden((ids) => ids.add(fileId));
    },
    [changeHidden]
  );

  const restoreFileToGallery = useCallback(
    (fileId: string) => changeHidden((ids) => ids.delete(fileId)),
    [changeHidden]
  );

  const markDeleteSent = useCallback((fileId: string) => {
    sentDeletesRef.current.add(fileId);
  }, []);

  const reloadGallery = useCallback(async (options: { preserveOrder?: boolean } = {}) => {
    setDuplicateGroups(null);
    setDuplicateScanError(null);
    await loadGalleryPage({ reset: true, ...options });
  }, [loadGalleryPage]);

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
    duplicateGroups,
    duplicateScanError,
    sourceSites,
    galleryHasMore,
    galleryLocation,
    galleryFilesLocation,
    galleryPageState,
    gallerySort,
    starsEnabled,
    maxGridColumns,
    galleryFilters,
    galleryTagInput,
    // refs
    galleryLoadMoreRef,
    // callbacks
    onTagInputChange: setGalleryTagInput,
    onTagSearchNow: (value) => {
      setGalleryTagInput(value);
      applyTagSearch(value);
    },
    onFilterChange: (patch) =>
      setGalleryFilters((prev) => ({ ...prev, ...patch })),
    onSortChange: applyGallerySort,
    onGiveStar,
    onStarFile: starFile,
    onFileDeleted: (fileId) => {
      removeFileFromGallery(fileId);
      markDeleteSent(fileId);
    },
    onLoadMore: () => void loadGalleryPage()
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
