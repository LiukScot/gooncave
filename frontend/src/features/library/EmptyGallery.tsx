import { Link } from '@tanstack/react-router';
import { ImagePlus } from 'lucide-react';

import type { GalleryMedia } from './galleryFilters';

import { WavyProgress } from '@/components/WavyProgress';
import { SUGGESTION_PRESETS } from '@/features/booru-sites/BooruSitesPanelText';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import type { ActiveFilter } from '@/features/shell/SearchPanel';

/** Why the gallery shows no file: both media off, loading, offline, filters, or an empty library. */
export function EmptyGallery({
  media,
  loading,
  online,
  narrowed,
  onAdd,
  error,
  onShowAllMedia
}: {
  onAdd?: () => void;
  error: string | null;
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
      ) : error ? (
        <p role="alert">Could not load the library. {error}</p>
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
        <div className="welcome-actions">
          <CollectionLogos />
          <h2>Welcome to GoonCave</h2>
          <p>Keep your favorites from different sites together in one gallery.</p>
          <Link className="btn btn-primary" to="/app/settings/accounts">Connect an account</Link>
          {onAdd ? <button type="button" className="btn btn-outline-light" onClick={onAdd}>
            <ImagePlus aria-hidden="true" size={18} />Add files
          </button> : null}
        </div>
      )}
    </div>
  );
}

export function CollectionLogos() {
  return (
    <div className="flex items-center gap-3 mb-2" aria-hidden="true">
      {SUGGESTION_PRESETS.filter(({ key }) => ['E621', 'DANBOORU', 'FURAFFINITY'].includes(key)).map((site) => (
        <SiteLogo key={site.key} url={site.baseUrl} className="site-head-logo" />
      ))}
    </div>
  );
}
