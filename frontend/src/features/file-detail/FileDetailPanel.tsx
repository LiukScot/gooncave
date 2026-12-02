import { ChevronLeft } from 'lucide-react';
import React, { useState } from 'react';
import { createPortal } from 'react-dom';

import { fileLayerMedia } from './detailLayer';
import { DetailLayer, EmptyLayer, FileInfoSection, OpenItemSections } from './DetailLayer';
import {
  FileInfoList,
  FullscreenButton,
  OverlayButton,
  WindowBarBack
} from './DetailSections';
import type { FetchState, PreviewSections, ProviderHighlight, ProviderMeta, TagEntry, TagGroup } from './fileDetailTypes';
import { FileMoreMenu } from './FileMoreMenu';
import { FileTagsSection } from './FileTagsSection';
import { SourcesDialog } from './SourcesDialog';
import { useFileSourceText } from './SourceTextSection';
import { NavArrows, StarOverlay, StarUndo } from './StarControls';
import { useDetailMedia } from './useDetailMedia';
import { useFileSiteInfo } from './useFileSiteInfo';
import { useRelatedPosts } from './useRelatedPosts';

import {
  API_BASE,
  type FavoriteSourceLink,
  type FileItem,
  type FileTagRefreshStatus
} from '@/api';
import { FileComments } from '@/features/explore/ExploreComments';
import { useOpenBooruPost } from '@/features/explore/useOpenBooruPost';
import { usePoolNavigators } from '@/features/pools/usePoolNavigators';
import { withShortcutHint } from '@/features/shortcuts/shortcuts';
import { useShortcuts } from '@/features/shortcuts/useShortcuts';
import { useExtraSettings } from '@/hooks/settings';
import { useShowsSection } from '@/stores/appearanceStore';
import { useExploreUiStore } from '@/stores/exploreUiStore';

/**
 * A neighbour's thumbnail, never the original: these off-screen neighbours are decorative and
 * used to pull the full file (three per open, more on every swipe), which is unusable on a
 * metered connection. Not lazy: they sit outside the viewport, and in fullscreen they are
 * display:none, so a lazy image would never load and a swipe would wait on the network.
 */
function NeighbourThumb({ file }: { file: FileItem }) {
  if (!file.thumbUrl) return null;
  return <img src={`${API_BASE}${file.thumbUrl}`} alt="" className="file-detail-media" decoding="async" />;
}

export type Props = {
  // Core file
  selectedFile: FileItem;
  /** Time left on the 24h cooldown, or null when a star can be given now. */
  starCooldownText: string | null;
  starsEnabled: boolean;
  /** A star is still inside its undo window. */
  pendingStar: boolean;

  // Media
  mediaFullscreen: boolean;
  onToggleFullscreen: () => void;

  // Navigation
  hasPrev: boolean;
  hasNext: boolean;
  navPeek: boolean;
  prevLoadedFile: FileItem | null;
  /** Tags and matches for the neighbours, so a swipe slides in filled. */
  prevSections: PreviewSections;
  nextSections: PreviewSections;
  nextLoadedFile: FileItem | null;

  // Swipe
  detailSwipeFrameRef: React.Ref<HTMLDivElement>;
  detailSwipeOffset: number;
  detailSwipeTransition: boolean;
  onDetailTouchStart: React.TouchEventHandler<HTMLDivElement>;
  // `touchmove` is bound natively by the controller (React's root listener is
  // passive, so preventDefault there is a no-op).
  onDetailTouchEnd: React.TouchEventHandler<HTMLDivElement>;

  // Action states
  shareState: FetchState;
  starState: FetchState;
  deleteState: FetchState;
  tagsLoading: boolean;
  tagRefreshStatus: FileTagRefreshStatus | null;
  providerState: FetchState;

  // Tags
  tagGroups: readonly TagGroup[];
  impliedTags: readonly string[];
  tagSourceSummary: string;
  tagsEditing: boolean;
  manualTagInput: string;
  manualTagCategory: string;
  onManualTagInputChange: (value: string) => void;
  onManualTagCategoryChange: (value: string) => void;
  onAddManualTag: () => void;
  onToggleTagsEditing: () => void;
  onRemoveTag: (entry: TagEntry) => void;
  onSelectTag: (tag: string, category: string) => void;
  onRefreshTags: () => void;

  // Provider / source
  providerHighlights: readonly ProviderHighlight[];
  favoriteSourceLinks: readonly FavoriteSourceLink[];
  providerMeta: ProviderMeta | null;
  nextAutoScanText: string;
  displayFilterActive: boolean;
  onRunAllProviders: () => void;

  // File actions
  shareSupported: boolean;
  onDownloadFile: () => void;
  onGiveStar: () => void;
  onUndoStar: () => void;
  onDeleteFile: (id: string) => void;
  /** The original is on this device now, after "Keep on device" downloaded it. */
  onFileKept: (id: string, locationType: FileItem['locationType']) => void;
  onClose: () => void;
  onGoRelative: (delta: number) => void;

  // Render helper for the active media (image/video).
  renderFileMedia: (file: FileItem) => React.ReactNode;
};

export function FileDetailPanel(props: Props): React.ReactElement {
  const {
    selectedFile,
    starCooldownText,
    starsEnabled,
    pendingStar,
    mediaFullscreen,
    onToggleFullscreen,
    hasPrev,
    hasNext,
    navPeek,
    prevLoadedFile,
    nextLoadedFile,
    prevSections,
    nextSections,
    detailSwipeFrameRef,
    detailSwipeOffset,
    detailSwipeTransition,
    onDetailTouchStart,
    onDetailTouchEnd,
    shareState,
    starState,
    deleteState,
    tagsLoading,
    tagRefreshStatus,
    providerState,
    tagGroups,
    impliedTags,
    tagSourceSummary,
    tagsEditing,
    manualTagInput,
    manualTagCategory,
    onManualTagInputChange,
    onManualTagCategoryChange,
    onAddManualTag,
    onToggleTagsEditing,
    onRemoveTag,
    onSelectTag,
    onRefreshTags,
    providerHighlights,
    favoriteSourceLinks,
    providerMeta,
    nextAutoScanText,
    displayFilterActive,
    onRunAllProviders,
    shareSupported,
    onDownloadFile,
    onGiveStar,
    onUndoStar,
    onDeleteFile,
    onFileKept,
    onClose,
    onGoRelative,
    renderFileMedia
  } = props;

  // The tooltips carry the live binding rather than a hardcoded key, so a
  // remapped shortcut is discoverable from the button it drives (issue #282).
  const shortcuts = useShortcuts();
  const { fullscreenActions } = useExtraSettings();
  const { zoom, mediaShape, doubleTap, overlay } = useDetailMedia({
    itemKey: selectedFile.id,
    fullscreen: mediaFullscreen,
    toggleFullscreen: onToggleFullscreen
  });
  // The booru group this file's post belongs to. Read on open: the grid only
  // knows *that* there is one, never which posts are in it.
  const related = useRelatedPosts({ kind: 'file', fileId: selectedFile.id });
  const openBooruPost = useOpenBooruPost();
  // The pools this file's post is a page of, read on open like the group
  // above: nothing local knows about a booru's reading order.
  const pools = usePoolNavigators({ kind: 'file', fileId: selectedFile.id });
  const [sourcesOpen, setSourcesOpen] = useState(false);
  const sourceTexts = useFileSourceText(selectedFile.id);
  const siteInfo = useFileSiteInfo(selectedFile.id);
  const starOverlay = (
    <StarOverlay
      starsEnabled={starsEnabled}
      cooldownText={starCooldownText}
      pending={pendingStar}
      busy={starState.loading}
      title={withShortcutHint('Give a star', shortcuts.voteUp)}
      onGive={onGiveStar}
    />
  );

  const openedFromHistory = useExploreUiStore((state) => state.fileOpensFromHistory);
  // Never in fullscreen: there the picture is the whole screen, and the way
  // back out of that is the fullscreen toggle, not a second arrow.
  const backButton = (
    <OverlayButton
      icon={ChevronLeft}
      className="file-detail-overlay-back"
      label={openedFromHistory ? 'Back to History' : 'Back to gallery'}
      onClick={onClose}
    />
  );

  // The file-level actions float at the screen's bottom right with the star, not in a
  // section header. Read from the right: the menu, then the action chosen in Appearance.
  const moreMenu = (
    <FileMoreMenu
      file={selectedFile}
      vote={starOverlay}
      onKept={onFileKept}
      deleting={deleteState.loading}
      deleteTitle={withShortcutHint('Delete file', shortcuts.delete)}
      onDelete={() => void onDeleteFile(selectedFile.id)}
      onShare={() => setSourcesOpen(true)}
      menuOnly={mediaFullscreen}
    />
  );

  const fullscreenToggle = (
    <FullscreenButton
      fullscreen={mediaFullscreen}
      shortcut={shortcuts.fullscreen}
      onToggle={onToggleFullscreen}
    />
  );

  // A neighbour is made of its thumbnail and already-fetched tags.
  const shows = useShowsSection();
  const renderLayer = (
    file: FileItem | null,
    direction: 'prev' | 'next' | null,
    sections: PreviewSections
  ) => {
    if (!file) return <EmptyLayer direction={direction} />;
    const active = direction === null;
    return (
      <DetailLayer
        media={fileLayerMedia(file)}
        direction={direction}
        fullscreen={mediaFullscreen}
        gestures={{ zoom, mediaShape, doubleTap }}
        arrows={
          <NavArrows
            peek={navPeek}
            hasPrev={hasPrev}
            hasNext={hasNext}
            prevTitle={withShortcutHint('Previous file', shortcuts.prev)}
            nextTitle={withShortcutHint('Next file', shortcuts.next)}
            onGo={onGoRelative}
          />
        }
        picture={active ? renderFileMedia(file) : <NeighbourThumb file={file} />}
        back={backButton}
        actions={moreMenu}
        actionsInFullscreen={fullscreenActions}
        fullscreenToggle={fullscreenToggle}
      >
        {active ? (
          <OpenItemSections
            pools={pools.pools}
            related={related}
            relatedExpected={Boolean(file.hasRelations)}
            onOpenRelated={openBooruPost}
            texts={sourceTexts}
          />
        ) : null}
        {shows('tags') ? (
          <FileTagsSection
            active={active}
            groups={sections.tagGroups}
            sourceSummary={sections.tagSourceSummary}
            implied={impliedTags}
            editing={tagsEditing}
            loading={tagsLoading}
            refreshStatus={tagRefreshStatus}
            manualTagInput={manualTagInput}
            manualTagCategory={manualTagCategory}
            onManualTagInputChange={onManualTagInputChange}
            onManualTagCategoryChange={onManualTagCategoryChange}
            onAddManualTag={() => void onAddManualTag()}
            onToggleEditing={onToggleTagsEditing}
            onRefresh={() => void onRefreshTags()}
            onRemoveTag={onRemoveTag}
            onSelectTag={onSelectTag}
          />
        ) : null}
        {active && shows('comments') ? <FileComments fileId={file.id} /> : null}
        {shows('info') ? (
          <FileInfoSection>
            {active ? (
              <FileInfoList file={file} siteInfo={siteInfo} starsEnabled={starsEnabled} testId="star-count" />
            ) : null}
          </FileInfoSection>
        ) : null}
        {active && starState.error ? (
          <div className="text-destructive text-sm mb-2">{starState.error}</div>
        ) : null}
      </DetailLayer>
    );
  };

  const starUndo = pendingStar ? <StarUndo onUndo={onUndoStar} /> : null;

  return (
    <div
      ref={detailSwipeFrameRef}
      className={`file-detail-frame${overlay.active ? ' is-overlay-active' : ''}${overlay.dismissed ? ' is-overlay-dismissed' : ''}${mediaFullscreen ? ' is-fullscreen' : ''}${
        selectedFile.mediaType === 'VIDEO' ? ' is-video' : ''
      }${detailSwipeOffset !== 0 || detailSwipeTransition ? ' is-swiping' : ''}`}
      onPointerMoveCapture={overlay.onPointerActivity}
      onPointerLeave={overlay.onPointerActivity}
      onPlayCapture={overlay.show}
      onPointerDownCapture={overlay.onPointerDownCapture}
      onPointerUpCapture={overlay.onPointerUpCapture}
      onClickCapture={overlay.onClickCapture}
      onPointerCancelCapture={overlay.onPointerCancelCapture}
      onTouchStart={onDetailTouchStart}
      onTouchEnd={onDetailTouchEnd}
      onTouchCancel={onDetailTouchEnd}
    >
      {starUndo && mediaFullscreen ? starUndo : null}
      {starUndo && !mediaFullscreen ? createPortal(starUndo, document.body) : null}
      {mediaFullscreen ? null : (
        <WindowBarBack label={openedFromHistory ? 'Back to History' : 'Back to gallery'} onClick={onClose} />
      )}
      <div
        className={`file-detail-track${detailSwipeTransition ? ' is-transitioning' : ''}`}
        style={{
          transform: `translate3d(calc(-100% - var(--file-detail-swipe-gap) + ${detailSwipeOffset}px), 0, 0)`
        }}
      >
        {renderLayer(prevLoadedFile, 'prev', prevSections)}
        {renderLayer(selectedFile, null, { tagGroups, tagSourceSummary })}
        {renderLayer(nextLoadedFile, 'next', nextSections)}
      </div>
      {/* Outside the track: a per-panel control would travel with the swipe,
          and the neighbour's copy would slide in beside it. */}
      <SourcesDialog
        open={sourcesOpen}
        onOpenChange={setSourcesOpen}
        highlights={providerHighlights}
        favoriteSources={favoriteSourceLinks}
        providerMeta={providerMeta}
        nextAutoScanText={nextAutoScanText}
        emptyLabel={
          !providerMeta?.hasRuns
            ? 'No scan results yet.'
            : displayFilterActive
              ? 'No matches for selected sources yet.'
              : 'No high-confidence matches yet.'
        }
        scanBusy={providerState.loading}
        scanError={providerState.error}
        onRunAllProviders={() => void onRunAllProviders()}
        saveFile={{
          shareSupported,
          busy: shareState.loading,
          onSave: () => void onDownloadFile()
        }}
      />
      {mediaFullscreen ? fullscreenToggle : null}
    </div>
  );
}
