import { useNavigate } from '@tanstack/react-router';
import { useEffect, useRef } from 'react';

import { EmptyGallery } from './EmptyGallery';
import { SORT_LABELS, galleryFilterChips } from './galleryFilters';
import { galleryFloatingAction, galleryPanelActions } from './GalleryQuickActions';
import { TagSearchInput } from './TagSearchInput';
import { useGallerySelectionActions } from './useGallerySelectionActions';
import { VirtualGalleryMasonry } from './VirtualGalleryMasonry';

import type { BooruSite, DuplicateGroup, FileItem } from '@/api';
import { WavyProgress } from '@/components/WavyProgress';
import { SelectionBar } from '@/features/selection/SelectionBar';
import { TagPromptDialog } from '@/features/selection/TagPromptDialog';
import { useGridSelection } from '@/features/selection/useGridSelection';
import { FeatureUnavailable } from '@/features/shell/FeatureUnavailable';
import {
  PanelChoice,
  PanelMultiChoice,
  PanelSection,
  SearchPanel
} from '@/features/shell/SearchPanel';
import { useOnline } from '@/lib/online';
import { useErrorToast } from '@/lib/useErrorToast';
import { useAppearanceStore } from '@/stores/appearanceStore';

export type FetchState = { loading: boolean; error: string | null };
export type GallerySort = 'rated' | 'mtime_desc' | 'mtime_asc' | 'random';

/** The same favorites sync as Settings → Accounts → Sync favorites. */
export type GalleryFavoritesSync = {
  running: boolean;
  error: string | null;
  onSync: () => void;
};

export interface GalleryViewProps {
  // --- state ---
  libraryAvailable?: boolean;
  favoritesSync?: GalleryFavoritesSync;
  /** Adds files the person picks to the library; with it a small "Add files" button floats beside the lens. */
  onAddFiles?: (files: File[]) => void;
  /** Picks from the photo library instead, where the originals can be deleted after adding. */
  onAddFromPhotos?: () => void;
  /** The library folder, set where the app can show it in the file manager. */
  openFolderRoot?: string;
  galleryFiles: FileItem[];
  duplicateGroups: DuplicateGroup[] | null;
  duplicateScanError: string | null;
  sourceSites: BooruSite[];
  galleryHasMore: boolean;
  /** The file open over the list, if any. */
  openFileId?: string | null;
  /** The list asked for: all files, or only the ones on this device. */
  galleryLocation?: string;
  /** The list `galleryFiles` holds, which stays the old one until the new one arrives. */
  galleryFilesLocation?: string;
  galleryPageState: FetchState;
  gallerySort: GallerySort;
  /** Gates the "Most stars" sort and the per-card star chip. */
  starsEnabled: boolean;
  maxGridColumns: number;
  galleryFilters: { photos: boolean; videos: boolean; downloaded: boolean };
  galleryTagInput: string;

  // --- refs ---
  galleryLoadMoreRef: React.RefObject<HTMLDivElement | null>;

  // --- callbacks ---
  onTagInputChange: (value: string) => void;
  onTagSearchNow: (value: string) => void;
  onFilterChange: (
    patch: Partial<{ photos: boolean; videos: boolean; downloaded: boolean }>
  ) => void;
  onSortChange: (sort: GallerySort) => void;
  onFileOpen: (file: FileItem) => void;
  onGiveStar: (fileId: string) => Promise<void>;
  /** Gives a star like `onGiveStar`, but throws on failure so a bulk action can count it. */
  onStarFile: (fileId: string) => Promise<void>;
  onFileDeleted: (fileId: string) => void;
  onLoadMore: () => void;
}

export function GalleryView({
  libraryAvailable = true,
  favoritesSync,
  onAddFiles,
  onAddFromPhotos,
  openFolderRoot,
  galleryFiles,
  duplicateGroups,
  duplicateScanError,
  sourceSites,
  galleryHasMore,
  openFileId,
  galleryLocation,
  galleryFilesLocation,
  galleryPageState,
  gallerySort,
  starsEnabled,
  maxGridColumns,
  galleryFilters,
  galleryTagInput,
  galleryLoadMoreRef,
  onTagInputChange,
  onTagSearchNow,
  onFilterChange,
  onSortChange,
  onFileOpen,
  onGiveStar,
  onStarFile,
  onFileDeleted,
  onLoadMore
}: GalleryViewProps) {
  const selection = useGridSelection();
  const selectedIds = galleryFiles.map((file) => file.id).filter((id) => selection.selected.has(id));
  const { active: selecting, exit: exitSelection } = selection;
  // A new search can hide every selected file; taps would keep selecting with no bar to say so.
  useEffect(() => {
    if (selecting && selectedIds.length === 0) exitSelection();
  }, [selecting, selectedIds.length, exitSelection]);
  const { actions: selectionActions, tagPrompt, applyTags, closeTagPrompt } = useGallerySelectionActions({
    selectedIds,
    starsEnabled,
    onStarFile,
    onFileDeleted,
    onDone: selection.exit
  });
  const pickerRef = useRef<HTMLInputElement>(null);
  const pickFiles = () => (onAddFromPhotos ? onAddFromPhotos() : pickerRef.current?.click());
  const quick = useAppearanceStore((state) => state.quickActions.gallery);
  const online = useOnline();
  const navigate = useNavigate();
  useErrorToast(favoritesSync?.error && `Favorites sync: ${favoritesSync.error}`, {
    action: {
      label: 'Open Accounts',
      onClick: () => void navigate({ to: '/app/settings/accounts' })
    }
  }, { onlyOnline: true });
  useErrorToast(galleryPageState.error && `Library: ${galleryPageState.error}`);
  useErrorToast(
    duplicateScanError && `Duplicate stacks unavailable: ${duplicateScanError}`
  );

  const clearSearch = () => onTagSearchNow('');
  const showAllMedia = () => onFilterChange({ photos: true, videos: true });
  const { media, narrowed, filters } = galleryFilterChips({
    filters: galleryFilters,
    sort: gallerySort,
    query: galleryTagInput.trim(),
    online,
    onSearch: onTagSearchNow,
    onFilterChange,
    onSortChange
  });

  return (
    <div className="col-12">
      <div className="card bg-transparent text-foreground border-0 h-full content-shell-card">
        <div className="card-body">
          <SearchPanel
            title="Search and filter the library"
            actions={galleryPanelActions({ favoritesSync, quick, online, onAddFiles, openFolderRoot, pickFiles })}
            floatingActions={galleryFloatingAction({ favoritesSync, quick, online, onAddFiles, pickFiles })}
            filters={filters}
            search={
              <TagSearchInput
                value={galleryTagInput}
                onChange={onTagInputChange}
                onClear={clearSearch}
                onPick={onTagSearchNow}
                onSubmit={() => onTagSearchNow(galleryTagInput)}
                placeholder="tags · ~either · -not · stars:>5"
              />
            }
          >
            <PanelSection label="Show">
              <PanelMultiChoice
                label="Show"
                options={[
                  {
                    label: 'Photos',
                    pressed: galleryFilters.photos,
                    onToggle: () => onFilterChange({ photos: !galleryFilters.photos })
                  },
                  {
                    label: 'Videos',
                    pressed: galleryFilters.videos,
                    onToggle: () => onFilterChange({ videos: !galleryFilters.videos })
                  },
                  {
                    label: 'Downloaded',
                    pressed: galleryFilters.downloaded || !online,
                    disabled: !online,
                    onToggle: () => onFilterChange({ downloaded: !galleryFilters.downloaded })
                  }
                ]}
              />
            </PanelSection>
            <PanelSection label="Order by">
              <PanelChoice
                label="Order by"
                value={gallerySort}
                options={(Object.keys(SORT_LABELS) as GallerySort[])
                  .filter((sort) => sort !== 'rated' || starsEnabled)
                  .map((sort) => ({ value: sort, label: SORT_LABELS[sort] }))}
                onChange={onSortChange}
              />
            </PanelSection>
          </SearchPanel>

          {onAddFiles ? (
            <input
              ref={pickerRef}
              className="sr-only"
              type="file"
              name="add-files"
              aria-label="Choose files to add"
              accept="image/*,video/*"
              multiple
              tabIndex={-1}
              onChange={(event) => {
                onAddFiles(Array.from(event.target.files ?? []));
                // The same files can be picked again.
                event.target.value = '';
              }}
            />
          ) : null}

          {galleryFiles.length === 0 && !libraryAvailable ? (
            <FeatureUnavailable feature="Folder import" />
          ) : galleryFiles.length === 0 ? (
            <EmptyGallery
              onAdd={onAddFiles ? pickFiles : undefined}
              error={galleryPageState.error}
              media={media}
              loading={galleryPageState.loading}
              online={online}
              narrowed={narrowed}
              onShowAllMedia={showAllMedia}
            />
          ) : (
            <>
              <VirtualGalleryMasonry
                selected={selection.selected}
                gridProps={selection.gridProps}
                files={galleryFiles}
                duplicateGroups={duplicateGroups ?? undefined}
                sourceSites={sourceSites}
                starsEnabled={starsEnabled}
                maxGridColumns={maxGridColumns}
                openFileId={openFileId}
                location={galleryLocation}
                filesLocation={galleryFilesLocation}
                hasMore={galleryHasMore}
                onLoadMore={onLoadMore}
                onGiveStar={onGiveStar}
                onFileOpen={onFileOpen}
              />
              {galleryHasMore ? (
                <div className="flex justify-center mt-4">
                  {galleryPageState.loading ? (
                    <WavyProgress label="Loading more files" />
                  ) : (
                    <button className="btn btn-outline-light btn-sm" onClick={onLoadMore}>
                      Load more
                    </button>
                  )}
                </div>
              ) : null}
              <div ref={galleryLoadMoreRef} className="gallery-load-sentinel" />
              {selection.active && !openFileId ? (
                <SelectionBar
                  count={selectedIds.length}
                  actions={selectionActions}
                  onSelectAll={() => selection.selectAll(galleryFiles.map((file) => file.id))}
                  onCancel={selection.exit}
                />
              ) : null}
              {tagPrompt ? (
                <TagPromptDialog
                  title={tagPrompt === 'add' ? `Add tags to ${selectedIds.length} files` : `Remove tags from ${selectedIds.length} files`}
                  confirmLabel={tagPrompt === 'add' ? 'Add' : 'Remove'}
                  onSubmit={(tags) => void applyTags(tagPrompt, tags)}
                  onClose={closeTagPrompt}
                />
              ) : null}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
