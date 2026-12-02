import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  createElement,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type SyntheticEvent
} from 'react';

import type { Props as FileDetailPanelProps } from './FileDetailPanel';
import { buildProviderMeta, formatNextSearch } from './fileDetailText';
import type { FetchState, ProviderMeta, TagEntry } from './fileDetailTypes';
import { OriginalMedia } from './OriginalMedia';
import {
  buildProviderHighlights,
  buildTagGroups,
  buildTagSourceSummary,
  canonicalizeSourceKey
} from './sections';
import { canShareFiles, shareOrDownloadFile } from './share';
import { formatStarCooldown, useNow } from './star';
import { useDetailKeyboard } from './useDetailKeyboard';
import { useBodyScrollLock, useDetailSwipe } from './useDetailSwipe';
import { useFileTagActions, useSelectFileTag } from './useFileTagActions';
import { usePendingDelete } from './usePendingDelete';
import { usePendingStar } from './usePendingStar';
import { restartVideoLoop, rewindVideoBeforeEnd } from './videoLoop';
import { VideoPlayer } from './VideoPlayer';
import { readVideoSound, writeVideoSound } from './videoVolume';

import {
  api,
  API_BASE,
  type FavoriteSourceLink,
  type FileItem,
  type FileTag,
  type ProviderRun,
  type SourceSettings
} from '@/api';
import { notifyActionError } from '@/features/explore/actionToast';
import { useBooruSites } from '@/hooks/booru-sites';
import { useDeviceProfile } from '@/hooks/device';
import { useExtraSettings } from '@/hooks/settings';
import { useFileTags } from '@/hooks/tags';
import { basenameFromPath } from '@/lib/format';
import { queryKeys } from '@/lib/query-keys';
import { transitionView } from '@/lib/viewTransitions';
import { logDeveloper } from '@/lib/windowErrorLog';

// Capability, not state: it cannot change while the tab is open.
const shareSupported = canShareFiles();

const IDLE: FetchState = { loading: false, error: null };
const NO_PROVIDER_RUNS: readonly ProviderRun[] = [];
const NO_TAGS: FileTag[] = [];
const NO_IMPLIED_TAGS: string[] = [];
const NO_FAVORITE_SOURCES: FavoriteSourceLink[] = [];

/** The last action of one kind and its file: another file must not show it. */
type FileAction<State> = State & { fileId: string; loading: boolean };

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

export type FileDetailGalleryDep = {
  files: FileItem[];
  currentIndex: number;
  goRelative: (delta: number) => void;
};

export type FileDetailControllerInput = {
  gallery: FileDetailGalleryDep;
  sourceSettings: SourceSettings;
  /** Owned by the URL (`fs` search param) so the back gesture exits it. */
  mediaFullscreen: boolean;
  onFullscreenChange: (next: boolean) => void;
  onClose: () => void;
  /** Fires when a delete is confirmed, before its undo window: the gallery hides the file. */
  onFileDeleted: (fileId: string) => void;
  /** Fires once the server has deleted the file. */
  onDeleteSent: (fileId: string) => void;
  /** Shows a file the gallery hid again, on undo or a failed delete. */
  onFileRestored: (fileId: string) => void;
};

export type FileDetailControllerOutput = {
  selectedFile: FileItem | null;
  openFile: (file: FileItem) => void;
  closeFile: (options?: { syncUrl?: boolean }) => void;
  // Same handler the panel gets, exposed for callers outside it. The star is
  // held for the undo window before it is sent, so this returns immediately
  // and never reports the settled result; the gallery follows selectedFile
  // instead.
  onGiveStar: () => void;
  panelProps: FileDetailPanelProps;
};

// ---------------------------------------------------------------------------
// Hook
// ---------------------------------------------------------------------------

export function useFileDetailController(
  input: FileDetailControllerInput
): FileDetailControllerOutput {
  const {
    gallery,
    sourceSettings,
    mediaFullscreen,
    onFullscreenChange,
    onClose,
    onFileDeleted,
    onDeleteSent,
    onFileRestored
  } = input;
  const queryClient = useQueryClient();
  const { starsEnabled, videoSkipSeconds } = useExtraSettings();
  const capabilities = useDeviceProfile().data?.capabilities;
  // The app's own share sheet: the page's one opens on iPhone as a small panel pinned to the button.
  const nativeShare = capabilities?.shareSheet === true;
  const booruSitesQuery = useBooruSites();
  const trashQuery = useQuery({ queryKey: queryKeys.trash.settings(), queryFn: api.getTrashSettings });
  // Unknown counts as off, so the dialog never promises a restore that may not exist.
  const trashDays = trashQuery.data?.enabled ? trashQuery.data.days : null;

  const [selectedFile, setSelectedFile] = useState<FileItem | null>(null);
  const [shareState, setShareState] = useState<FetchState>(IDLE);
  const [scan, setScan] = useState<FileAction<FetchState> | null>(null);
  // --- provider & tags data ------------------------------------------------
  // Each comes from the open file's own query: what the neighbours already loaded shows in the
  // render where the file changes, and a late answer about another file cannot show here.
  const selectedId = selectedFile?.id ?? null;
  const providersQuery = useQuery({
    queryKey: queryKeys.files.providers(selectedId ?? ''),
    queryFn: () => api.getProviders(selectedId as string),
    enabled: Boolean(selectedId)
  });
  const providersError = providersQuery.error;
  useEffect(() => {
    if (providersError) {
      logDeveloper(`The source search status of a file did not load: ${providersError.message}`);
    }
  }, [providersError]);
  const providerRuns = providersQuery.data?.providers;
  const providerInfo = providerRuns ?? NO_PROVIDER_RUNS;
  const nextSearch = providersQuery.data?.nextSearch ?? null;
  const tagsQuery = useFileTags(selectedId);
  const tagsError = tagsQuery.error;
  useEffect(() => {
    if (tagsError) notifyActionError('Could not update the tags', tagsError);
  }, [tagsError]);
  const fileTags = tagsQuery.data?.tags ?? NO_TAGS;
  const impliedTags = tagsQuery.data?.implied ?? NO_IMPLIED_TAGS;
  const favoriteSources = tagsQuery.data?.favoriteSources;
  const favoriteSourceLinks = tagsQuery.data?.favoriteSourceLinks ?? NO_FAVORITE_SOURCES;
  const tagActions = useFileTagActions(selectedId);
  // A refetch behind tags that are already on screen is not "updating".
  const tagsLoading = tagsQuery.isLoading || tagActions.tagActionLoading;
  const providerState = scan?.fileId === selectedId ? scan : IDLE;

  const currentVideoRef = useRef<HTMLVideoElement | null>(null);
  const [navPeek, setNavPeek] = useState(false);

  const activeIndex = gallery.currentIndex;
  const hasPrev = activeIndex > 0;
  // Note: galleryHasMore not available here — conservative false; App must wire
  // goRelative that handles load-more internally.
  const hasNext = activeIndex >= 0 && activeIndex < gallery.files.length - 1;
  const prevLoadedFile =
    activeIndex > 0 ? (gallery.files[activeIndex - 1] ?? null) : null;
  const nextLoadedFile =
    activeIndex >= 0 && activeIndex < gallery.files.length - 1
      ? (gallery.files[activeIndex + 1] ?? null)
      : null;

  // The swipe only reports the gesture; which file it lands on is decided
  // here, once the outgoing panel has finished sliding away.
  const swipe = useDetailSwipe({
    open: Boolean(selectedFile),
    itemKey: selectedFile?.id ?? null,
    canPrev: Boolean(prevLoadedFile),
    canNext: Boolean(nextLoadedFile),
    onCommit: useCallback(
      (delta: -1 | 1) => {
        const target = delta < 0 ? prevLoadedFile : nextLoadedFile;
        if (target) setSelectedFile(target);
      },
      [nextLoadedFile, prevLoadedFile]
    )
  });

  // ---------------------------------------------------------------------------
  // Derived file values
  // ---------------------------------------------------------------------------

  const selectedFileName = selectedFile
    ? basenameFromPath(selectedFile.path) || selectedFile.path
    : '';
  // A minute is finer than the countdown's own resolution, so the label never
  // sits visibly stale, and it costs one re-render per minute.
  const now = useNow(60_000);
  const starCooldownText = formatStarCooldown(
    selectedFile?.nextStarAt ?? null,
    now
  );

  // ---------------------------------------------------------------------------
  // Source settings derived sets
  // ---------------------------------------------------------------------------

  const displayFilterActive =
    (sourceSettings.displayInitialized ?? false) ||
    sourceSettings.display.length > 0;

  const displaySet = useMemo(() => {
    if (!displayFilterActive) return new Set<string>();
    return new Set(sourceSettings.display.map(canonicalizeSourceKey));
  }, [displayFilterActive, sourceSettings.display]);

  // Keyed by raw site.id: top-match lookups feed lowercased keys from
  // sourceKeyFromResult, so this relies on booru site ids being lowercase
  // UUIDs. If that ever breaks the label degrades to the UUID (pre-fix state).
  const booruSiteNameById = useMemo(
    () =>
      Object.fromEntries(
        (booruSitesQuery.data ?? []).map((site) => [site.id, site.name])
      ),
    [booruSitesQuery.data]
  );

  // ---------------------------------------------------------------------------
  // Tag groups (derived from fileTags)
  // ---------------------------------------------------------------------------

  const tagGroups = useMemo(() => buildTagGroups(fileTags), [fileTags]);

  const tagSourceSummary = useMemo(
    () => buildTagSourceSummary(fileTags, booruSiteNameById, favoriteSources),
    [booruSiteNameById, favoriteSources, fileTags]
  );

  // ---------------------------------------------------------------------------
  // Provider highlights (derived from providerInfo + source settings)
  // ---------------------------------------------------------------------------

  const highlightContext = useMemo(
    () => ({ displayFilterActive, displaySet, booruSiteNameById }),
    [booruSiteNameById, displayFilterActive, displaySet]
  );

  const providerHighlights = useMemo(
    () => buildProviderHighlights(providerInfo, highlightContext),
    [highlightContext, providerInfo]
  );

  // ---------------------------------------------------------------------------
  // Provider meta (derived from the saved runs + nextSearch)
  // ---------------------------------------------------------------------------

  const providerMeta = useMemo<ProviderMeta | null>(
    () => (providerRuns ? buildProviderMeta(providerRuns, nextSearch) : null),
    [nextSearch, providerRuns]
  );

  // Not memoised, so `useNow` above counts it down. `now` itself can be a minute old, and would
  // show a search that is due as a minute away.
  const nextAutoScanText = formatNextSearch(nextSearch);

  // The neighbours are fetched, not just prefetched: the preview panels show
  // their tags and matches while the swipe is in flight, so a file slides in
  // already filled instead of carrying empty sections that only populate once
  // it becomes current.
  const prevTags = useFileTags(prevLoadedFile?.id ?? null);
  const nextTags = useFileTags(nextLoadedFile?.id ?? null);

  const buildPreviewSections = useCallback(
    (
      tags: readonly FileTag[] | undefined,
      previewFavoriteSources: readonly string[] | undefined
    ) => ({
      tagGroups: buildTagGroups(tags ?? []),
      tagSourceSummary: buildTagSourceSummary(
        tags ?? [],
        booruSiteNameById,
        previewFavoriteSources
      )
    }),
    [booruSiteNameById]
  );

  const prevSections = useMemo(
    () =>
      buildPreviewSections(
        prevTags.data?.tags,
        prevTags.data?.favoriteSources
      ),
    [buildPreviewSections, prevTags.data]
  );
  const nextSections = useMemo(
    () =>
      buildPreviewSections(
        nextTags.data?.tags,
        nextTags.data?.favoriteSources
      ),
    [buildPreviewSections, nextTags.data]
  );

  // ---------------------------------------------------------------------------
  // Effects: nav peek + reset on file change
  // ---------------------------------------------------------------------------

  useEffect(() => {
    setNavPeek(false);
    if (!selectedFile) return;
    setNavPeek(true);
    const timer = window.setTimeout(() => setNavPeek(false), 1200);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedFile?.id]);

  useBodyScrollLock(mediaFullscreen || swipe.locked);

  // ---------------------------------------------------------------------------
  // Effects: keyboard navigation
  // ---------------------------------------------------------------------------

  const closeFile = useCallback(
    (options?: { syncUrl?: boolean }) => {
      // Without a URL to rewrite the close follows a navigation that is
      // already under way, and that one owns the animation.
      if (options?.syncUrl === false) {
        setSelectedFile(null);
        return;
      }
      transitionView('detail-close', () => {
        setSelectedFile(null);
        onClose();
      });
    },
    [onClose]
  );

  const { deleteState, onDeleteFile } = usePendingDelete({
    files: gallery.files,
    selectedFile,
    setSelectedFile,
    closeFile,
    sites: booruSitesQuery.data ?? [],
    sitesKnown: booruSitesQuery.isSuccess,
    trashDays,
    onFileDeleted,
    onDeleteSent,
    onFileRestored
  });
  const { starState, pendingStar, onGiveStar, onUndoStar } = usePendingStar(selectedFile, setSelectedFile);
  const selectTag = useSelectFileTag(closeFile);

  const openFile = useCallback((file: FileItem) => {
    setSelectedFile(file);
  }, []);

  const keyHandlers = useMemo(() => ({
    prev: () => gallery.goRelative(-1),
    next: () => gallery.goRelative(1),
    close: () => (mediaFullscreen ? onFullscreenChange(false) : closeFile()),
    fullscreen: () => onFullscreenChange(!mediaFullscreen),
    voteUp: starsEnabled ? onGiveStar : undefined,
    delete: () => {
      if (selectedFile) void onDeleteFile(selectedFile.id);
    }
  }), [gallery, mediaFullscreen, onFullscreenChange, closeFile, starsEnabled, onGiveStar, selectedFile, onDeleteFile]);
  useDetailKeyboard(Boolean(selectedFile), currentVideoRef, keyHandlers);

  const onDownloadFile = useCallback(async () => {
    if (!selectedFile) return;
    await shareOrDownloadFile(selectedFile, selectedFileName || `file-${selectedFile.id}`, nativeShare, setShareState);
  }, [nativeShare, selectedFile, selectedFileName]);

  const onRunAllProviders = useCallback(async () => {
    if (!selectedId) return;
    setScan({ fileId: selectedId, loading: true, error: null });
    const results = await Promise.allSettled([
      api.runProvider(selectedId, 'saucenao'),
      api.runProvider(selectedId, 'fluffle')
    ]);
    // The scan saved its matches, and copied the tags of the ones it trusts.
    await Promise.all([
      queryClient.invalidateQueries({
        queryKey: queryKeys.files.providers(selectedId)
      }),
      queryClient.invalidateQueries({ queryKey: queryKeys.files.tags(selectedId) })
    ]);
    const failure = results.find(
      (r): r is PromiseRejectedResult => r.status === 'rejected'
    );
    const error = failure
      ? failure.reason instanceof Error
        ? failure.reason.message
        : String(failure.reason)
      : null;
    setScan((current) =>
      current?.fileId === selectedId ? { ...current, loading: false, error } : current
    );
  }, [selectedId, queryClient]);

  const onFileKept = useCallback((fileId: string, locationType: FileItem['locationType']) => {
    setSelectedFile((prev) =>
      prev && prev.id === fileId ? { ...prev, locationType } : prev
    );
    // Automatic search only looks for files whose original is here.
    void queryClient.invalidateQueries({ queryKey: queryKeys.files.providers(fileId) });
  }, [queryClient]);

  // ---------------------------------------------------------------------------
  // renderFileMedia helper
  // ---------------------------------------------------------------------------

  // Keyed by file id so React remounts the element instead of swapping src on
  // the existing one: a reused <img>/<video> keeps painting the previous
  // frame until the new file decodes, which reads as the old image flashing
  // back after a swipe. The wrap shows the (already cached) thumbnail
  // underneath while the original loads.
  const renderFileMedia = useCallback((file: FileItem): ReactNode => {
    const render = ({ key, onError }: { key: number; onError: () => void }) => file.mediaType === 'VIDEO'
      ? createElement(VideoPlayer, {
        key,
        onError,
        // `volume` is a DOM property, not an attribute, so React cannot set it
        // declaratively. The element is keyed by file id, so every opened
        // video picks up whatever level the player was left at last time.
        ref: (element: HTMLVideoElement | null) => {
          // Only the current panel renders a <video> — the neighbours are
          // thumbnails — so this always points at the open file.
          currentVideoRef.current = element;
          if (!element) return;
          const sound = readVideoSound();
          element.volume = sound.volume;
          element.muted = sound.muted;
        },
        onVolumeChange: (event: SyntheticEvent<HTMLVideoElement>) => {
          const { volume, muted } = event.currentTarget;
          writeVideoSound({ volume, muted });
        },
        onTimeUpdate: (event: SyntheticEvent<HTMLVideoElement>) => {
          rewindVideoBeforeEnd(event.currentTarget);
        },
        onEnded: (event: SyntheticEvent<HTMLVideoElement>) => {
          restartVideoLoop(event.currentTarget);
        },
        src: `${API_BASE}/files/${file.id}/content`,
        skipSeconds: videoSkipSeconds,
        playsInline: true,
        preload: 'metadata',
        className: 'file-detail-media'
      })
      : createElement('img', {
        key,
        onError,
        src: `${API_BASE}/files/${file.id}/content`,
        alt: file.path,
        className: 'file-detail-media'
      });
    return createElement(OriginalMedia, { key: file.id, fileId: file.id, render });
  }, [videoSkipSeconds]);

  // ---------------------------------------------------------------------------
  // Assemble panelProps — must match FileDetailPanel.Props exactly
  // ---------------------------------------------------------------------------

  const panelProps = useMemo<FileDetailPanelProps>(() => {
    // selectedFile is guaranteed non-null when FileDetailPanel renders
    // (App.tsx only mounts it when selectedFile truthy), but the type
    // requires FileItem (not null). Use a fallback object to satisfy TS
    // without casting; App.tsx must guard before spreading.
    const file = selectedFile!;

    return {
      selectedFile: file,
      starCooldownText,
      starsEnabled,
      pendingStar,

      mediaFullscreen,
      onToggleFullscreen: () => onFullscreenChange(!mediaFullscreen),

      hasPrev,
      hasNext,
      navPeek,
      prevLoadedFile,
      nextLoadedFile,
      prevSections,
      nextSections,

      detailSwipeFrameRef: swipe.frameRef,
      detailSwipeOffset: swipe.offset,
      detailSwipeTransition: swipe.transitioning,
      onDetailTouchStart: swipe.onTouchStart,
      onDetailTouchEnd: swipe.onTouchEnd,

      shareState,
      starState,
      deleteState,
      tagsLoading,
      tagRefreshStatus: tagActions.tagRefreshStatus,
      providerState,

      tagGroups,
      impliedTags,
      tagSourceSummary,
      tagsEditing: tagActions.tagsEditing,
      manualTagInput: tagActions.manualTagInput,
      manualTagCategory: tagActions.manualTagCategory,
      onManualTagInputChange: tagActions.setManualTagInput,
      onManualTagCategoryChange: tagActions.setManualTagCategory,
      onAddManualTag: () => void tagActions.addManualTag(),
      onToggleTagsEditing: tagActions.toggleTagsEditing,
      onRemoveTag: (entry: TagEntry) => void tagActions.removeTag(entry),
      onSelectTag: (tag: string, category: string) => void selectTag(tag, category),
      onRefreshTags: () => void tagActions.refreshTags(),

      providerHighlights,
      favoriteSourceLinks,
      providerMeta,
      nextAutoScanText,
      displayFilterActive,
      onRunAllProviders: () => void onRunAllProviders(),

      shareSupported: shareSupported || nativeShare,
      onDownloadFile: () => void onDownloadFile(),
      onGiveStar,
      onUndoStar,
      onDeleteFile: (id: string) => void onDeleteFile(id),
      onFileKept,
      onClose: closeFile,
      onGoRelative: (delta: number) => gallery.goRelative(delta),

      renderFileMedia
    };
  }, [
    selectedFile,
    nativeShare,
    starCooldownText,
    starsEnabled,
    pendingStar,
    mediaFullscreen,
    hasPrev,
    hasNext,
    navPeek,
    prevLoadedFile,
    nextLoadedFile,
    prevSections,
    nextSections,
    swipe,
    onFullscreenChange,
    shareState,
    starState,
    deleteState,
    tagsLoading,
    providerState,
    tagGroups,
    impliedTags,
    tagSourceSummary,
    tagActions,
    selectTag,
    providerHighlights,
    favoriteSourceLinks,
    providerMeta,
    nextAutoScanText,
    displayFilterActive,
    onRunAllProviders,
    onDownloadFile,
    onGiveStar,
    onUndoStar,
    onDeleteFile,
    onFileKept,
    closeFile,
    gallery,
    renderFileMedia
  ]);

  return {
    selectedFile,
    openFile,
    closeFile,
    onGiveStar,
    panelProps
  };
}
