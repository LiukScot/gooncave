import {
  Outlet,
  useLocation,
  useNavigate,
  useRouter,
  useSearch
} from '@tanstack/react-router';
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef
} from 'react';

import { AppMenu } from './AppMenu';
import { LibraryRepairNotice } from './LibraryRepairNotice';
import { listenForPresses } from './pressShape';
import { listenForToastFloor } from './toastFloor';
import { useDetailAnchor } from './useDetailAnchor';
import { useDetailUrlSync, useMirrorOpenFile } from './useDetailUrlSync';
import { useGalleryExploreBridge } from './useGalleryExploreBridge';
import { useGalleryFollowsLibrary } from './useGalleryFollowsLibrary';
import { GALLERY_SCROLL_KEY, rememberListPlace } from './windowScroll';

import { api, type DeviceProfile, type FileItem } from '@/api';
import { useDuplicatesController } from '@/features/duplicates/useDuplicatesController';
import { useSourceFavoritesController } from '@/features/favorites-source/useSourceFavoritesController';
import { useFileDetailController } from '@/features/file-detail/useFileDetailController';
import { useFileImport } from '@/features/folders/useFileImport';
import { useFoldersController } from '@/features/folders/useFoldersController';
import { useGalleryController } from '@/features/library/useGalleryController';
import { poolBack } from '@/features/pools/PoolHeaderActions';
import { useDeviceProfile } from '@/hooks/device';
import { useLibraryVersion } from '@/hooks/files';
import { useEdgeSwipeBack } from '@/lib/edgeSwipeBack';
import { galleryTileImage, transitionView } from '@/lib/viewTransitions';
import { useExploreUiStore } from '@/stores/exploreUiStore';

type AppShellContextValue = {
  authUser: DeviceProfile;
  sourceFavoritesCtl: ReturnType<typeof useSourceFavoritesController>;
  duplicatesCtl: ReturnType<typeof useDuplicatesController>;
  galleryCtl: ReturnType<typeof useGalleryController>;
  fileDetailCtl: ReturnType<typeof useFileDetailController>;
  openGalleryFile: (file: FileItem) => void;
  /** Adds files the person picked to the library; `undefined` when there is no library to add to. */
  addFiles: ((files: File[]) => void) | undefined;
  /** Opens the iPhone photo picker; `undefined` when there is no library to add to. */
  addFromPhotos: (() => void) | undefined;
};

const AppShellContext = createContext<AppShellContextValue | null>(null);

export function useAppShellContext() {
  const value = useContext(AppShellContext);
  if (!value) {
    throw new Error('AppShell context missing');
  }
  return value;
}

export function AppShell() {
  const profile = useDeviceProfile();
  if (profile.isPending) return <div className="container page-shell" role="status">Opening your library…</div>;
  if (profile.isError) return (
    <div className="container page-shell">
      <h1 className="page-title">Library unavailable</h1>
      <p role="alert">{profile.error.message} Check free disk space and folder permissions.</p>
      <button className="btn btn-primary" type="button" onClick={() => void profile.refetch()}>Open library again</button>
    </div>
  );
  return <DeviceAppShell authUser={profile.data} />;
}

function DeviceAppShell({ authUser }: { authUser: DeviceProfile }) {
  const navigate = useNavigate();
  const exploreNav = useExploreUiStore((state) => state.detailNav);
  const setGalleryBridge = useExploreUiStore(
    (state) => state.setGalleryBridge
  );

  const selectedFileRef = useRef<FileItem | null>(null);
  const { anchorRef: anchorFileIdRef, track: trackAnchor, markAside } =
    useDetailAnchor();
  const openFileRef = useRef<(file: FileItem) => void>(() => undefined);
  const galleryCtlRef = useRef<ReturnType<typeof useGalleryController> | null>(
    null
  );

  const libraryRoot = authUser.libraryRoot ?? '';

  const sourceFavoritesCtl = useSourceFavoritesController({
    authUser
  });

  const foldersCtl = useFoldersController({
    authUser,
    libraryRoot
  });


  const duplicatesCtl = useDuplicatesController({
    authUser
  });

  const galleryCtl = useGalleryController({ authUser });
  galleryCtlRef.current = galleryCtl;

  const rootFolderId =
    authUser.capabilities?.library === false
      ? null
      : foldersCtl.rootFolderId;
  const { dragging: draggingFiles, addFiles, addFromPhotos } = useFileImport(rootFolderId, () =>
    void galleryCtlRef.current?.showNewest()
  );

  const goRelativeWrapper = useCallback(
    async (delta: number) => {
      const currentId = anchorFileIdRef.current;
      if (!currentId) return;
      const idx = galleryCtl.selectedFileIndex(currentId);
      if (idx === -1) return;
      const nextFile = galleryCtl.galleryFiles[idx + delta];
      if (nextFile) {
        openFileRef.current(nextFile);
        return;
      }
      if (delta > 0 && galleryCtl.galleryHasMore) {
        const loaded = await galleryCtl.goRelative(currentId, delta);
        // The file may have been closed or changed while the page loaded.
        if (loaded && anchorFileIdRef.current === currentId) openFileRef.current(loaded);
      }
    },
    [anchorFileIdRef, galleryCtl]
  );

  useGalleryExploreBridge({
    galleryControllerRef: galleryCtlRef,
    anchorIdRef: anchorFileIdRef,
    openFileRef,
    navigate,
    setGalleryBridge
  });
  const currentIndex = anchorFileIdRef.current
    ? galleryCtl.selectedFileIndex(anchorFileIdRef.current)
    : -1;

  // --- detail view URL state ------------------------------------------------
  // The gallery route owns `fileId` and `fs`, but the detail controller lives
  // here, so read the search
  // params loosely rather than binding to the gallery route.
  const router = useRouter();
  const { pathname } = useLocation();
  const search = useSearch({ strict: false }) as {
    fileId?: string;
    fs?: boolean;
  };
  const urlFileId = search.fileId;

  const fullscreen = Boolean(search.fs);
  const onGalleryRoute = pathname === '/app/gallery';
  // Not under an open file: its screen asks for enough already, and closing it reads the news.
  const libraryVersion = useLibraryVersion(onGalleryRoute && !urlFileId);
  useGalleryFollowsLibrary(
    libraryVersion.data,
    onGalleryRoute,
    onGalleryRoute && !urlFileId,
    (keepPlace) => void galleryCtlRef.current?.refreshGallery(keepPlace)
  );

  // Track whether *we* pushed the entry, so closing pops it instead of
  // stacking a replace on top — otherwise open/close cycles pile up history
  // entries and the back gesture needs one press per cycle to escape.
  const detailEntryPushedRef = useRef(false);
  const fullscreenEntryPushedRef = useRef(false);

  // Only react to the URL *losing* the state (back button, or a replace that
  // dropped our entry). Checking during render would clobber the flag on the
  // re-render that happens between the click and the navigation committing.
  useEffect(() => {
    if (urlFileId) return;
    detailEntryPushedRef.current = false;
    useExploreUiStore.setState({ fileOpensFromHistory: false });
  }, [urlFileId]);

  useEffect(() => {
    if (!fullscreen) fullscreenEntryPushedRef.current = false;
  }, [fullscreen]);

  useEffect(() => listenForPresses(), []);
  useEffect(() => listenForToastFloor(), []);

  const closeGalleryDetailUrl = useCallback(() => {
    if (detailEntryPushedRef.current) {
      detailEntryPushedRef.current = false;
      router.history.back();
      return;
    }
    void navigate({
      to: '/app/gallery',
      replace: true,
      search: { fileId: undefined, fs: undefined }
    });
  }, [navigate, router]);

  const setFullscreen = useCallback(
    (next: boolean) => {
      // The URL-sync effect writes fileId asynchronously after a file opens,
      // so urlFileId can still be undefined for a render or two. Fall back
      // to the ref (updated synchronously on select) so entering fullscreen
      // right after opening a file doesn't drop the id from the URL.
      const fileId = urlFileId ?? selectedFileRef.current?.id;
      if (next) {
        fullscreenEntryPushedRef.current = true;
        void navigate({
          to: '/app/gallery',
          search: { fileId, fs: true }
        });
        return;
      }
      if (fullscreenEntryPushedRef.current) {
        fullscreenEntryPushedRef.current = false;
        router.history.back();
        return;
      }
      void navigate({
        to: '/app/gallery',
        replace: true,
        search: { fileId, fs: undefined }
      });
    },
    [navigate, router, urlFileId]
  );

  const fileDetailCtl = useFileDetailController({
    gallery: {
      files: galleryCtl.galleryFiles,
      currentIndex,
      goRelative: (delta) => void goRelativeWrapper(delta)
    },
    sourceSettings: sourceFavoritesCtl.sourceSettings,
    mediaFullscreen: fullscreen,
    onFullscreenChange: setFullscreen,
    onClose: closeGalleryDetailUrl,
    onFileDeleted: galleryCtl.removeFileFromGallery,
    onDeleteSent: galleryCtl.markDeleteSent,
    onFileRestored: galleryCtl.restoreFileToGallery
  });

  selectedFileRef.current = fileDetailCtl.selectedFile;
  const selectedId = fileDetailCtl.selectedFile?.id ?? null;
  trackAnchor(selectedId);

  const setOpenLibraryAside = useExploreUiStore(
    (state) => state.setOpenLibraryAside
  );
  const { openFile: openDetailFile } = fileDetailCtl;
  useEffect(() => {
    if (!onGalleryRoute || !selectedId) {
      setOpenLibraryAside(null);
      return;
    }
    setOpenLibraryAside(async (fileId) => {
      const file =
        galleryCtl.galleryFiles.find((item) => item.id === fileId) ??
        (await api.getFile(fileId));
      if (!file) return false;
      markAside(file.id);
      openDetailFile(file);
      return true;
    });
    return () => setOpenLibraryAside(null);
  }, [galleryCtl.galleryFiles, markAside, onGalleryRoute, openDetailFile, selectedId, setOpenLibraryAside]);

  useEdgeSwipeBack(
    () => {
      if (!onGalleryRoute || !selectedFileRef.current || fullscreen) return false;
      if (detailEntryPushedRef.current) return true;
      const fileId = selectedFileRef.current.id;
      return {
        leave: closeGalleryDetailUrl,
        stay: () => {
          void navigate({
            to: '/app/gallery',
            replace: true,
            search: { fileId, fs: undefined }
          });
        }
      };
    },
    // Going forward again reopens the file from the URL, which is not a push.
    () => {
      detailEntryPushedRef.current = true;
    }
  );

  // A pool's back leads to the grid it was opened from (PoolBackButton), not to
  // the post before it in history. Here and not in the pool page: the hook has
  // to outlive the page, or the release of the finger finds no listener.
  useEdgeSwipeBack(() => {
    if (pathname !== '/app/pool') return false;
    const { to, search } = poolBack(useExploreUiStore.getState().poolOrigin);
    return {
      leave: () => {
        void navigate({ to, search });
      },
      stay: () => router.history.back()
    };
  });

  // The URL follows from the sync effect below, which is the only place that
  // writes it. Doing it here too raced the effect and could replace the
  // gallery's own history entry with the file's.
  // On openFile, not the controller: the controller is a new object every render, and a new
  // callback here re-renders every gallery card.
  const { closeFile, openFile } = fileDetailCtl;
  const openGalleryFile = useCallback(
    (file: FileItem) => {
      rememberListPlace(GALLERY_SCROLL_KEY);
      transitionView('detail-open', () => openFile(file), galleryTileImage(file.id));
    },
    [openFile]
  );

  // prev/next moves between files with the detail already open, so it opens
  // without recording a position — the window sits at the top of the detail
  // view by then, and the gallery's own position is already saved.
  openFileRef.current = fileDetailCtl.openFile;

  useDetailUrlSync({
    onGalleryRoute,
    urlFileId,
    fullscreen,
    selectedFile: fileDetailCtl.selectedFile,
    galleryFiles: galleryCtl.galleryFiles,
    openFile,
    closeFile,
    navigate,
    detailEntryPushedRef
  });
  useMirrorOpenFile(fileDetailCtl.selectedFile, galleryCtl.updateFile);

  const duplicatesViewProps = duplicatesCtl.viewProps;

  useEffect(() => {
    if ('scrollRestoration' in history) history.scrollRestoration = 'manual';
  }, []);

  const value = useMemo<AppShellContextValue>(
    () => ({
      authUser,
      sourceFavoritesCtl,
      duplicatesCtl: {
        ...duplicatesCtl,
        viewProps: duplicatesViewProps
      },
      galleryCtl,
      fileDetailCtl,
      openGalleryFile,
      addFiles: rootFolderId ? addFiles : undefined,
      addFromPhotos: rootFolderId ? addFromPhotos : undefined
    }),
    [
      authUser,
      duplicatesCtl,
      addFiles,
      addFromPhotos,
      duplicatesViewProps,
      fileDetailCtl,
      rootFolderId,
      galleryCtl,
      openGalleryFile,
      sourceFavoritesCtl
    ]
  );

  return (
    <AppShellContext.Provider value={value}>
      <div className="app-frame bg-page-background text-foreground min-h-screen">
        <LibraryRepairNotice
          hidden={Boolean(fileDetailCtl.selectedFile) || Boolean(exploreNav)}
        />
        {/* Hidden while a file or post is open: its own back button on the
            picture is the way out. */}
        <AppMenu
          detailOpen={Boolean(fileDetailCtl.selectedFile) || Boolean(exploreNav)}
        />
        <div className="search-lens-slot" />
        <div className="container page-shell">
          <Outlet />
        </div>
        {draggingFiles ? (
          <div className="file-drop-overlay" aria-hidden="true">
            <p>Drop to add to your library</p>
          </div>
        ) : null}
      </div>
    </AppShellContext.Provider>
  );
}
