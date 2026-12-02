import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import type { Props as FileDetailPanelProps } from './FileDetailPanel';
import type { FetchState, TagEntry } from './fileDetailTypes';
import { buildTagGroups, buildTagSourceSummary } from './sections';
import { canShareFiles, shareOrDownloadFile } from './share';
import { formatStarCooldown, useNow } from './star';
import { useDetailKeyboard } from './useDetailKeyboard';
import { useBodyScrollLock, useDetailSwipe } from './useDetailSwipe';
import { useFileMedia } from './useFileMedia';
import { useFileSources } from './useFileSources';
import { useFileTagActions, useSelectFileTag } from './useFileTagActions';
import { useNeighbourSections } from './useNeighbourSections';
import { usePendingDelete } from './usePendingDelete';
import { usePendingStar } from './usePendingStar';

import {
  api,
  type FavoriteSourceLink,
  type FileItem,
  type FileTag,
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

// Capability, not state: it cannot change while the tab is open.
const shareSupported = canShareFiles();

const IDLE: FetchState = { loading: false, error: null };
const NO_TAGS: FileTag[] = [];
const NO_IMPLIED_TAGS: string[] = [];
const NO_FAVORITE_SOURCES: FavoriteSourceLink[] = [];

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

/**
 * The files either side of the open one in the loaded gallery. `hasNext` says nothing of pages
 * not loaded yet: the gallery's goRelative loads them itself.
 */
export const galleryNeighbours = (files: FileItem[], index: number) => {
  const placed = index >= 0;
  const prevLoadedFile = index > 0 ? (files[index - 1] ?? null) : null;
  const nextLoadedFile = placed ? (files[index + 1] ?? null) : null;
  return {
    hasPrev: index > 0,
    hasNext: placed && index < files.length - 1,
    prevLoadedFile,
    nextLoadedFile
  };
};

/** How long the arrows show after a file opens, so a phone reader sees they are there. */
const NAV_PEEK_MS = 1200;

/** Whether the arrows are showing themselves off: for a moment after each file opens. */
export function useNavPeek(fileId: string | null): boolean {
  const [peek, setPeek] = useState(false);
  useEffect(() => {
    setPeek(fileId !== null);
    if (fileId === null) return;
    const timer = window.setTimeout(() => setPeek(false), NAV_PEEK_MS);
    return () => window.clearTimeout(timer);
  }, [fileId]);
  return peek;
}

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
  // --- provider & tags data ------------------------------------------------
  // Each comes from the open file's own query: what the neighbours already loaded shows in the
  // render where the file changes, and a late answer about another file cannot show here.
  const selectedId = selectedFile?.id ?? null;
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

  const currentVideoRef = useRef<HTMLVideoElement | null>(null);
  const { hasPrev, hasNext, prevLoadedFile, nextLoadedFile } = galleryNeighbours(
    gallery.files,
    gallery.currentIndex
  );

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

  const sources = useFileSources(selectedId, sourceSettings, booruSiteNameById);
  const { prevSections, nextSections } = useNeighbourSections(
    prevLoadedFile?.id ?? null,
    nextLoadedFile?.id ?? null,
    booruSiteNameById
  );

  // ---------------------------------------------------------------------------
  // Effects: nav peek + reset on file change
  // ---------------------------------------------------------------------------

  const navPeek = useNavPeek(selectedId);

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

  const onFileKept = useCallback((fileId: string, locationType: FileItem['locationType']) => {
    setSelectedFile((prev) =>
      prev && prev.id === fileId ? { ...prev, locationType } : prev
    );
    // Automatic search only looks for files whose original is here.
    void queryClient.invalidateQueries({ queryKey: queryKeys.files.providers(fileId) });
  }, [queryClient]);

  const renderFileMedia = useFileMedia(videoSkipSeconds, currentVideoRef);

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
      providerState: sources.state,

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

      providerHighlights: sources.highlights,
      favoriteSourceLinks,
      providerMeta: sources.meta,
      nextAutoScanText: sources.nextAutoScanText,
      displayFilterActive: sources.displayFilterActive,
      onRunAllProviders: () => void sources.runAll(),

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
    tagGroups,
    impliedTags,
    tagSourceSummary,
    tagActions,
    selectTag,
    favoriteSourceLinks,
    sources,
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
