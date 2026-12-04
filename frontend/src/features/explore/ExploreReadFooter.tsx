import type { ExplorePost } from '@/api';
import { WavyProgress } from '@/components/WavyProgress';
import { queueLoadedReads } from '@/features/read-marks/readQueue';

/** Load more at work, with what a long load is doing when the core says. */
function LoadingMore({ status }: { status?: string | null }) {
  return (
    <div className="flex flex-col items-center gap-2 text-muted-foreground" role="status">
      <WavyProgress label="Loading more posts" />
      {status ? <span className="text-sm">{status}</span> : null}
    </div>
  );
}

export function ExploreReadFooter({
  posts,
  hasMore,
  readHidden,
  readTrackingEnabled,
  unreadOnly,
  loading,
  loadingStatus,
  onLoadMore,
  onMarkLoadedRead
}: {
  posts: Pick<ExplorePost, 'siteId' | 'siteName' | 'remoteId'>[];
  hasMore: boolean;
  readHidden: boolean;
  readTrackingEnabled: boolean;
  unreadOnly: boolean;
  loading: boolean;
  /** What a long load is doing, shown beside its progress. */
  loadingStatus?: string | null;
  onLoadMore: () => Promise<ExplorePost[]>;
  onMarkLoadedRead: () => void;
}) {
  if (hasMore && (posts.length > 0 || readHidden)) {
    return (
      <div className="flex justify-center mt-4">
        {loading ? (
          <LoadingMore status={loadingStatus} />
        ) : (
          <button
            type="button"
            className="btn btn-outline-light btn-sm"
            onClick={() => {
              if (readTrackingEnabled) {
                queueLoadedReads('Load more', posts);
              }
              void onLoadMore();
            }}
          >
            Load more
          </button>
        )}
      </div>
    );
  }
  if (!unreadOnly || posts.length === 0) return null;
  return (
    <div className="flex justify-center mt-4">
      <button
        type="button"
        className="btn btn-outline-light btn-sm"
        disabled={loading}
        onClick={onMarkLoadedRead}
      >
        Mark as read
      </button>
    </div>
  );
}
