import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { fetchGalleryFiles, fillToDepth, type GalleryRequest } from './galleryFetch';
import { EMPTY_LIST, nextGalleryList, withoutFiles, type GalleryList } from './galleryList';
import { pageWindow, rememberGalleryList } from './galleryPaging';
import type { FetchState } from './GalleryView';
import type { useGalleryQuery } from './useGalleryQuery';
import { useHiddenFiles } from './useHiddenFiles';

import type { FileItem } from '@/api';

type GalleryQuery = ReturnType<typeof useGalleryQuery>;

/**
 * The gallery's files: the pages loaded for the search on screen, the lists kept for searches
 * left, and the files hidden while their delete is pending. `request` null shows nothing.
 */
export function useGalleryList({
  request,
  cacheKey,
  galleryLocation
}: {
  request: GalleryQuery['request'];
  cacheKey: string;
  galleryLocation: GalleryQuery['location'];
}) {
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

  /**
   * Shows the search on screen again: its kept list at once when there is one, then its first
   * page. Between all files and the ones on this device the old list stays until the new one
   * arrives: emptying it would drop the reader to the top of the page, and the masonry needs
   * it to find their file in the new list.
   */
  const reopen = useCallback(() => {
    const cached = galleryCacheRef.current.get(cacheKey);
    if (cached) setGalleryList(cached);
    else if (lastLocationRef.current === galleryLocation) setGalleryList(EMPTY_LIST);
    lastLocationRef.current = galleryLocation;
    void loadGalleryPage({ reset: true });
  }, [cacheKey, galleryLocation, loadGalleryPage]);

  /** Drops every kept list: their files or their order no longer hold. */
  const forgetKept = useCallback(() => galleryCacheRef.current.clear(), []);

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
    (fileId: string, update: Partial<FileItem> | ((file: FileItem) => Partial<FileItem>)) => {
      const patch = (file: FileItem) =>
        file.id === fileId ? { ...file, ...(typeof update === 'function' ? update(file) : update) } : file;
      setGalleryList((list) => ({ ...list, files: list.files.map(patch) }));
      for (const [key, kept] of galleryCacheRef.current) {
        galleryCacheRef.current.set(key, { ...kept, files: kept.files.map(patch) });
      }
    },
    []
  );

  const selectedFileIndex = useCallback(
    (id: string) => galleryFilesRef.current.findIndex((file) => file.id === id),
    []
  );

  return {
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
  };
}
