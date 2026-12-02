import type { GalleryMedia } from './galleryFilters';

import { WavyProgress } from '@/components/WavyProgress';
import type { ActiveFilter } from '@/features/shell/SearchPanel';

/** Why the gallery shows no file: both media off, loading, offline, filters, or an empty library. */
export function EmptyGallery({
  media,
  loading,
  online,
  narrowed,
  onShowAllMedia
}: {
  media: GalleryMedia;
  loading: boolean;
  online: boolean;
  narrowed: ActiveFilter[];
  onShowAllMedia: () => void;
}) {
  return (
    <div className="gallery-empty text-muted-foreground">
      {media === 'none' ? (
        <>
          <p>Nothing to show: Photos and Videos are both off.</p>
          <button className="btn btn-outline-light btn-sm mt-2" type="button" onClick={onShowAllMedia}>
            Show photos and videos
          </button>
        </>
      ) : loading ? (
        <div className="flex flex-col items-center gap-4" role="status">
          <WavyProgress label="Loading files" />
          Loading files…
        </div>
      ) : !online && narrowed.length === 0 ? (
        <p>No signal in the cave, and nothing downloaded to keep you company. Everything else comes back when you reconnect.</p>
      ) : narrowed.length > 0 ? (
        <>
          <p>No files match these filters.</p>
          <button
            className="btn btn-outline-light btn-sm mt-2"
            type="button"
            onClick={() => narrowed.forEach((filter) => filter.clear())}
          >
            Clear filters
          </button>
        </>
      ) : (
        <p>No files yet. Add pictures and videos to your library folder, or connect your accounts to sync favorites from all your sites</p>
      )}
    </div>
  );
}
