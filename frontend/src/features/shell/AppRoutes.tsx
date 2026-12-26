import { useQuery } from '@tanstack/react-query';
import { Outlet, useParams, useRouter, useSearch } from '@tanstack/react-router';
import { Images } from 'lucide-react';
import { useEffect, useRef } from 'react';

import { useAppShellContext } from './AppShell';
import { FeatureUnavailable } from './FeatureUnavailable';
import { PageTitle } from './PageTitle';
import { BackupTip, FileSourcesTip, SetupTip } from './SetupTip';
import { GALLERY_SCROLL_KEY, useWindowScrollScreen } from './windowScroll';

import { api } from '@/api';
import { UpdateCard } from '@/features/app-update/UpdateCard';
import { AddSitePicker, AddSiteStep, presetByChoice } from '@/features/booru-sites/AddSitePage';
import { SitePage } from '@/features/booru-sites/SitePage';
import { DuplicatesView } from '@/features/duplicates/DuplicatesView';
import { ThumbnailMatching } from '@/features/duplicates/ThumbnailMatching';
import { forgetHistoryWithout } from '@/features/explore/exploreSnapshot';
import { ExploreView } from '@/features/explore/ExploreView';
import { FavoritesAccountsSettings } from '@/features/favorites-accounts/FavoritesAccountsSettings';
import { SourceFavoritesSettings } from '@/features/favorites-source/SourceFavoritesSettings';
import { FileDetailPanel } from '@/features/file-detail/FileDetailPanel';
import { GamesView } from '@/features/games/GamesView';
import { GalleryView } from '@/features/library/GalleryView';
import { PoolView } from '@/features/pools/PoolView';
import { AppearanceSettings } from '@/features/settings/AppearanceSettings';
import { BlacklistSettings } from '@/features/settings/BlacklistSettings';
import { ExtraSettings, StatisticsSetting } from '@/features/settings/ExtraSettings';
import { ReportIssueSettings } from '@/features/settings/ReportIssueSettings';
import { SettingsLoadGate } from '@/features/settings/SettingsLoadGate';
import { SettingsMenu } from '@/features/settings/SettingsMenu';
import { SettingsSubpage } from '@/features/settings/SettingsSubpage';
import { ShortcutSettings } from '@/features/settings/ShortcutSettings';
import { SubscriptionsSettings } from '@/features/settings/SubscriptionsSettings';
import { SyncSettings } from '@/features/settings/SyncSettings';
import { TrashSettings } from '@/features/settings/TrashSettings';
import { useBooruSites } from '@/hooks/booru-sites';
import { useExtraSettings } from '@/hooks/settings';
import { useEdgeSwipeBack } from '@/lib/edgeSwipeBack';
import { queryKeys } from '@/lib/query-keys';
import { useSettingsSlide } from '@/lib/settingsSlide';

export function GalleryRouteView() {
  const { authUser, galleryCtl, fileDetailCtl, openGalleryFile, sourceFavoritesCtl, addFiles, addFromPhotos } = useAppShellContext();
  const { deleteAddedPhotos, readTrackingEnabled, loaded: settingsLoaded } = useExtraSettings();
  const { closeFile } = fileDetailCtl;
  const favorites = sourceFavoritesCtl.favoritesAccountsProps;
  const favoritesSync =
    authUser.capabilities?.boorus !== false && authUser.capabilities?.favorites !== false
      ? {
          running:
            favorites.favoritesSyncState.loading ||
            favorites.favoritesSyncStatus?.status === 'running',
          error: favorites.favoritesSyncState.error,
          onSync: () => void favorites.runFavoritesSync(false)
        }
      : undefined;
  const openFileId = fileDetailCtl.selectedFile?.id;
  // Only a file really opened counts for History, never one scrolled past.
  useEffect(() => {
    if (!openFileId || !settingsLoaded || !readTrackingEnabled) return;
    forgetHistoryWithout(openFileId);
    api.markRead('opened', [openFileId]).catch((error: unknown) =>
      console.warn('[history] Could not record the opened file', openFileId, error)
    );
  }, [openFileId, settingsLoaded, readTrackingEnabled]);
  useWindowScrollScreen(
    openFileId
      ? { kind: 'detail', key: openFileId }
      : { kind: 'list', key: GALLERY_SCROLL_KEY }
  );

  // Leaving the gallery route drops the selection; the URL it came from is
  // already gone, so do not try to rewrite it.
  useEffect(
    () => () => {
      closeFile({ syncUrl: false });
    },
    [closeFile]
  );

  // The grid stays mounted under an open file, so closing it shows the decoded
  // tiles again instead of building every card from scratch.
  return (
    <>
      <div hidden={Boolean(fileDetailCtl.selectedFile)}>
        <div className="page-chrome">
          <PageTitle
            icon={<Images className="page-title-icon" aria-hidden="true" />}
            count={`${galleryCtl.galleryCountText} ${galleryCtl.galleryCountText === '1' ? 'item' : 'items'}`}
          >
            Library
          </PageTitle>
          <UpdateCard place="page" />
          <div className="row g-4">
            <GalleryView
              {...galleryCtl.viewProps}
              openFileId={openFileId ?? null}
              libraryAvailable={authUser.capabilities?.library !== false}
              favoritesSync={favoritesSync}
              onAddFiles={addFiles}
              onAddFromPhotos={authUser.capabilities?.photoLibrary && deleteAddedPhotos ? addFromPhotos : undefined}
              openFolderRoot={authUser.capabilities?.openFolder ? authUser.libraryRoot : undefined}
              onFileOpen={openGalleryFile}
            />
          </div>
          {authUser.capabilities?.sourceMatching !== false && !openFileId ? <FileSourcesTip /> : null}
        </div>
      </div>

      {fileDetailCtl.selectedFile ? (
        <FileDetailPanel {...fileDetailCtl.panelProps} />
      ) : null}
    </>
  );
}

export function ExploreRouteView() {
  const { authUser } = useAppShellContext();
  const { feed } = useSearch({ from: '/app/explore' });
  if (authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Explore" />;
  if (feed === 'subscribed' && authUser.capabilities?.subscriptions === false) return <FeatureUnavailable feature="Subscriptions" />;
  // Offline too: the core answers from its cache what this device loaded before.
  return <ExploreView feed={feed} />;
}

export function PoolRouteView() {
  const { authUser } = useAppShellContext();
  if (authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Pools" />;
  return <PoolView />;
}

export function GamesRouteView() {
  return <GamesView />;
}

// Layout for /app/settings/*: the outlet, and the copy of the page being left
// while it slides away. The index route renders the hub menu; each subgroup
// route below renders its own full page.
export function SettingsRouteView() {
  const router = useRouter();
  // Here and not in each page: the hook has to outlive the page it takes
  // the reader off, or the release of the finger finds no listener.
  // As in the post view, a settings page goes back from anywhere a finger slides right.
  useEdgeSwipeBack(
    () => router.state.location.pathname.replace(/\/$/, '') !== '/app/settings' && router.history.canGoBack(),
    undefined,
    { fromAnywhere: true }
  );
  const stageRef = useRef<HTMLDivElement>(null);
  const leavingRef = useRef<HTMLDivElement>(null);
  useSettingsSlide(stageRef, leavingRef);
  return (
    <div ref={stageRef} className="settings-stage">
      <div className="settings-page">
        <Outlet />
      </div>
      <div ref={leavingRef} className="settings-leaving" aria-hidden="true" />
    </div>
  );
}

export function SettingsIndexRouteView() {
  return <SettingsMenu />;
}

export function SettingsFileSourcesRouteView() {
  const { authUser, sourceFavoritesCtl } = useAppShellContext();
  if (authUser.capabilities?.sourceMatching === false) return <FeatureUnavailable feature="Source matching" />;
  return (
    <SettingsSubpage title="File sources">
      <div className="row g-0 settings-sections">
        <SourceFavoritesSettings {...sourceFavoritesCtl.sourceSettingsProps} />
      </div>
    </SettingsSubpage>
  );
}

export function SettingsDuplicatesRouteView() {
  const { authUser, duplicatesCtl } = useAppShellContext();
  const originals = useQuery({ queryKey: queryKeys.originals, queryFn: api.getOriginals });
  if (authUser.capabilities?.duplicates === false) return <FeatureUnavailable feature="Duplicate matching" />;
  return (
    <SettingsSubpage title="Matching images">
      <DuplicatesView {...duplicatesCtl.viewProps} />
      {authUser.capabilities?.sync === true ? <ThumbnailMatching keepAll={originals.data?.keepAll} /> : null}
    </SettingsSubpage>
  );
}

export function SettingsAppearanceRouteView() {
  return (
    <SettingsSubpage title="Appearance">
      <AppearanceSettings />
    </SettingsSubpage>
  );
}

export function SettingsSyncRouteView() {
  const { authUser } = useAppShellContext();
  if (authUser.capabilities?.sync !== true) return <FeatureUnavailable feature="Backup and sync" />;
  return (
    <SettingsSubpage title="Backup & sync">
      <SyncSettings />
    </SettingsSubpage>
  );
}

export function SettingsTrashRouteView() {
  return (
    <SettingsSubpage title="Trash">
      <TrashSettings />
    </SettingsSubpage>
  );
}

export function SettingsReportRouteView() {
  return (
    <SettingsSubpage title="Report issue">
      <ReportIssueSettings />
    </SettingsSubpage>
  );
}

export function SettingsExtraRouteView() {
  const { authUser } = useAppShellContext();
  return (
    <SettingsSubpage title="Extra">
      <div className="row g-4">
        <SettingsLoadGate section="extra" fallback={<StatisticsSetting />}>
          <ExtraSettings
            photoLibraryAvailable={authUser.capabilities?.photoLibrary === true}
          />
        </SettingsLoadGate>
      </div>
    </SettingsSubpage>
  );
}

export function SettingsBlacklistRouteView() {
  return (
    <SettingsSubpage title="Blacklist">
      <div className="row g-0 settings-sections">
        <SettingsLoadGate section="blacklist">
          <BlacklistSettings />
        </SettingsLoadGate>
      </div>
    </SettingsSubpage>
  );
}

export function SettingsShortcutsRouteView() {
  return (
    <SettingsSubpage title="Shortcuts">
      <div className="row g-0 settings-sections">
        <SettingsLoadGate section="shortcuts">
          <ShortcutSettings />
        </SettingsLoadGate>
      </div>
    </SettingsSubpage>
  );
}

export function SettingsAccountsRouteView() {
  const { authUser, sourceFavoritesCtl, galleryCtl, duplicatesCtl } = useAppShellContext();
  const count = galleryCtl.viewProps.sourceSites.filter((site) => site.enabled).length;
  const matching = duplicatesCtl.viewProps;
  if (authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Booru accounts" />;
  return (
    <SettingsSubpage title="Accounts">
      <FavoritesAccountsSettings
        favoritesAvailable={authUser.capabilities?.favorites !== false}
        {...sourceFavoritesCtl.favoritesAccountsProps}
      />
      {count === 1 && authUser.capabilities?.sync === true ? <BackupTip /> : null}
      {count >= 2 && authUser.capabilities?.duplicates !== false && !matching.loading && !matching.error &&
        matching.choice === 'off' ? <SetupTip name="matching" /> : null}
    </SettingsSubpage>
  );
}

export function SettingsAccountSiteRouteView() {
  const { authUser } = useAppShellContext();
  const { siteId } = useParams({ strict: false });
  const site = useBooruSites().data?.find((entry) => entry.id === siteId);
  if (authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Booru accounts" />;
  return (
    <SettingsSubpage title={site?.name ?? 'Site'} back="accounts">
      <SitePage siteId={siteId ?? ''} />
    </SettingsSubpage>
  );
}

export function SettingsAddSiteRouteView() {
  const { authUser } = useAppShellContext();
  if (authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Booru accounts" />;
  return (
    <SettingsSubpage title="Add a site" back="accounts">
      <AddSitePicker />
    </SettingsSubpage>
  );
}

export function SettingsAddSiteStepRouteView() {
  const { authUser } = useAppShellContext();
  const { choice } = useParams({ strict: false });
  if (authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Booru accounts" />;
  return (
    <SettingsSubpage title={presetByChoice(choice ?? '')?.name ?? 'Add a site'} back="add-site">
      <AddSiteStep choice={choice ?? ''} />
    </SettingsSubpage>
  );
}

export function SettingsSubscriptionsRouteView() {
  const { authUser } = useAppShellContext();
  if (authUser.capabilities?.subscriptions === false || authUser.capabilities?.boorus === false) return <FeatureUnavailable feature="Subscriptions" />;
  return (
    <SettingsSubpage
      title="Subscriptions"
    >
      <div className="row g-0 settings-sections">
        <SubscriptionsSettings />
      </div>
    </SettingsSubpage>
  );
}
