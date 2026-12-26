import { Link } from '@tanstack/react-router';
import { ArrowUp, History, Rss } from 'lucide-react';
import type { ReactNode } from 'react';

import type { ExploreController } from './useExploreController';
import { syncProgressText, type useSubscriptionProgress } from './useSubscriptionProgress';

import { WavyProgress } from '@/components/WavyProgress';
import { CollectionLogos } from '@/features/library/EmptyGallery';
import { OfflineNotice } from '@/features/shell/OfflineNotice';
import { scrollViewToTop } from '@/features/shell/viewReselect';

export function showsSubscriptionSetup(ctl: ExploreController, online: boolean) {
  return ctl.sort === 'subscribed' && !ctl.hasSubscriptions && online &&
    !ctl.loading && !ctl.sitesLoading && !ctl.readHidden && ctl.posts.length === 0;
}

/** Why there is nothing to show, once loading is over and no post was hidden as read. */
function EmptyFeedMessage({
  ctl,
  online,
  clearFilters
}: {
  ctl: ExploreController;
  online: boolean;
  clearFilters: ReactNode;
}) {
  if (ctl.sort === 'history' && !ctl.readTrackingEnabled) {
    return (
      <div className="welcome-actions">
        <History size={46} aria-hidden="true" />
        <h2>History is off</h2>
        <p>Turn on History to find posts you’ve seen and files you’ve opened.</p>
        <Link className="btn btn-primary" to="/app/settings/extra">Turn on History in Extra</Link>
      </div>
    );
  }
  if (ctl.sort === 'history') {
    return 'Posts you scroll past or open in Explore, and files you open in the Library, show up here, newest first.';
  }
  if (showsSubscriptionSetup(ctl, online)) {
    return (
      <div className="welcome-actions">
        <Rss size={46} aria-hidden="true" />
        <h2>Your subscriptions</h2>
        <p>Follow searches, artists and pools to see their latest posts here.</p>
        <Link className="btn btn-primary" to="/app/settings/subscriptions">Configure subscriptions</Link>
      </div>
    );
  }
  if (ctl.sort === 'subscribed') {
    return (
      <>
        <span className="block">
          No new posts match your subscriptions.{' '}
          <Link to="/app/settings/subscriptions">
            Manage subscriptions
          </Link>
          .
        </span>
        {clearFilters}
      </>
    );
  }
  if (ctl.noAccounts && !ctl.tagQuery && !ctl.siteErrors.length) {
    return (
      <div className="welcome-actions">
        <CollectionLogos />
        <h2>Explore GoonCave</h2>
        <p>Connect a site to browse posts and search by tag or artist.</p>
        <Link className="btn btn-primary" to="/app/settings/accounts">Connect an account</Link>
      </div>
    );
  }
  if (ctl.searchableSites.length === 0) {
    return (
      <>
        No sites support this search yet.{' '}
        <Link to="/app/settings/accounts">Configure booru accounts</Link>
      </>
    );
  }
  return (
    <>
      <span className="block">No posts match this search.</span>
      {clearFilters}
    </>
  );
}

function LoadingFeed({
  firstSubscriptionsLoad,
  syncProgress
}: {
  firstSubscriptionsLoad: boolean;
  syncProgress: ReturnType<typeof useSubscriptionProgress>;
}) {
  const text = syncProgress ? syncProgressText(syncProgress) : null;
  return (
    <div className="explore-loading text-muted-foreground" role="status">
      {firstSubscriptionsLoad ? (
        <>
          {/* Until the sync counts searches (sites loading, searches being
              prepared, the watchlist syncing) how much is left is unknown. */}
          <WavyProgress
            read={text?.count ? syncProgress?.read : undefined}
            total={text?.count ? syncProgress?.total : undefined}
            label="Reading your searches"
          />
          <span>{text?.label ?? 'Loading posts…'}</span>
          {text?.count && <span className="text-sm">{text.count}</span>}
          {text?.slow && <span className="text-sm">{text.slow}</span>}
        </>
      ) : (
        <>
          <WavyProgress label="Loading images" />
          Loading images…
        </>
      )}
    </div>
  );
}

/** What Explore shows while it has no post to show: loading, read, offline or empty. */
export function ExploreFeedStatus({
  ctl,
  online,
  firstSubscriptionsLoad,
  syncProgress,
  clearFilters
}: {
  ctl: ExploreController;
  online: boolean;
  firstSubscriptionsLoad: boolean;
  syncProgress: ReturnType<typeof useSubscriptionProgress>;
  clearFilters: ReactNode;
}) {
  const loading = ctl.loading || ctl.sitesLoading;
  if (ctl.readHidden && !loading) {
    return (
      <p className="text-muted-foreground py-5 text-center">
        {ctl.hasMore
          ? 'Everything loaded so far was already read.'
          : 'You have read everything this search has.'}
      </p>
    );
  }
  if (loading) {
    return <LoadingFeed firstSubscriptionsLoad={firstSubscriptionsLoad} syncProgress={syncProgress} />;
  }
  if (!online && ctl.sort !== 'history') {
    return <OfflineNotice className="explore-empty text-muted-foreground" />;
  }
  return (
    <div className="explore-empty text-muted-foreground">
      <EmptyFeedMessage ctl={ctl} online={online} clearFilters={clearFilters} />
    </div>
  );
}

/** New subscription posts waiting above, and sites slow enough to skip. */
export function ExploreFeedNotices({ ctl }: { ctl: ExploreController }) {
  return (
    <>
      {ctl.newSubscriptionPosts > 0 ? (
        // No height of its own: posts already on screen stay where they are.
        <div className="explore-new-posts">
          <button
            type="button"
            className="explore-new-posts-button"
            data-test-id="explore-new-posts"
            onClick={() => {
              scrollViewToTop();
              void ctl.retrySearch();
            }}
          >
            <ArrowUp aria-hidden="true" />
            {ctl.newSubscriptionPosts === 1
              ? 'Show 1 new post'
              : `Show ${ctl.newSubscriptionPosts} new posts`}
          </button>
        </div>
      ) : null}
      {ctl.slowSites.map((site) => (
        <div
          key={site.siteId}
          className="explore-site-error text-sm mb-2 flex flex-wrap items-center gap-2"
          role="status"
        >
          <span className="text-muted-foreground">
            {site.siteName} is taking a long time to answer.
          </span>
          <button
            type="button"
            className="btn btn-outline-light btn-sm"
            data-test-id="explore-skip-site"
            onClick={site.skip}
          >
            Skip {site.siteName}
          </button>
        </div>
      ))}
    </>
  );
}
