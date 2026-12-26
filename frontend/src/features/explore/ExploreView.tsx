import { Link } from '@tanstack/react-router';
import { Settings2 } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef } from 'react';

import { ExploreFeedGrid } from './ExploreFeedGrid';
import { ExploreFeedNotices, ExploreFeedStatus, showsSubscriptionSetup } from './ExploreFeedStatus';
import { feedDaysOf, feedTitle, periodNoteWindow } from './exploreGrid';
import { ExploreOpenPost } from './ExploreOpenPost';
import { ExploreReadFooter } from './ExploreReadFooter';
import { exploreNarrowing, ExploreSearchPanel } from './ExploreSearchPanel';
import { PopularPeriodNote } from './PopularPeriodNote';
import { useColumnCount } from './useColumnCount';
import { explorePostKey, useExploreController } from './useExploreController';
import { useExploreSelectionActions } from './useExploreSelectionActions';
import { useSiteErrorToasts } from './useSiteErrorToasts';
import { syncProgressText, useSubscriptionProgress } from './useSubscriptionProgress';

import type { ExploreFeed, ExplorePost } from '@/api';
import { UpdateCard } from '@/features/app-update/UpdateCard';
import { useScrolledPastRead } from '@/features/read-marks/useScrolledPastRead';
import { SelectionBar } from '@/features/selection/SelectionBar';
import { useGridSelection } from '@/features/selection/useGridSelection';
import { PageTitle } from '@/features/shell/PageTitle';
import { useExtraSettings } from '@/hooks/settings';
import { useOnline } from '@/lib/online';
import { transitionView } from '@/lib/viewTransitions';

export function ExploreView({
  feed
}: {
  feed?: ExploreFeed;
}) {
  const ctl = useExploreController({ feed });
  const firstSubscriptionsLoad =
    ctl.sort === 'subscribed' && ctl.posts.length === 0 && (ctl.loading || ctl.sitesLoading);
  // Load more also waits while the core reads older posts, which the progress names.
  const syncProgress = useSubscriptionProgress(ctl.sort === 'subscribed' && (ctl.loading || ctl.sitesLoading));
  const progressText = syncProgress ? syncProgressText(syncProgress) : null;
  const olderStatus =
    [syncProgress?.total === 0 ? progressText?.label : null, progressText?.slow].filter(Boolean).join(' ') || null;
  const { maxGridColumns } = useExtraSettings();
  const online = useOnline();
  useSiteErrorToasts(ctl.siteErrors, ctl.retrySearch, online);
  const [title, TitleIcon] = feedTitle(ctl.sort);
  const isHistory = ctl.sort === 'history';
  const narrowed = exploreNarrowing(ctl);
  const noteWindow = periodNoteWindow(ctl);
  const clearFilters = narrowed.length > 0 ? (
    <button
      type="button"
      className="btn btn-outline-light btn-sm mt-2"
      onClick={() => narrowed.forEach((filter) => filter.clear())}
    >
      Clear filters
    </button>
  ) : null;

  const [columnCount, masonryRef] = useColumnCount(maxGridColumns);
  // Scrolling History must not move its posts back to the top.
  const readGridRef = useScrolledPastRead(
    'post',
    ctl.readTrackingEnabled && ctl.sort !== 'history' && !ctl.selectedPost,
    ctl.posts.length,
    columnCount
  );

  const stacks = ctl.stacks;
  const feedDays = useMemo(
    () => feedDaysOf(stacks, ctl.sort, columnCount),
    [stacks, columnCount, ctl.sort]
  );

  const selection = useGridSelection();
  const { exit: exitSelection } = selection;
  // Another feed or search lists other posts; a selection does not carry over.
  useEffect(exitSelection, [ctl.sort, exitSelection]);
  const selectedStacks = stacks.filter((stack) => selection.selected.has(explorePostKey(stack[0])));
  const { active: selecting } = selection;
  // History filters reload the list without changing the feed and can hide every selected post.
  useEffect(() => {
    if (selecting && selectedStacks.length === 0) exitSelection();
  }, [selecting, selectedStacks.length, exitSelection]);
  const selectionActions = useExploreSelectionActions(ctl, selectedStacks);

  // Cards redraw only when what they show changes (`sameCard`), so their actions must not change
  // on every render; they read the current controller when they run.
  const cardActions = useRef({ openPost: ctl.openPost, votePost: ctl.votePost, toggleFavorite: ctl.toggleFavorite, isFavorited: ctl.isFavorited });
  cardActions.current = { openPost: ctl.openPost, votePost: ctl.votePost, toggleFavorite: ctl.toggleFavorite, isFavorited: ctl.isFavorited };
  const openCard = useCallback((active: ExplorePost) =>
    transitionView(
      'detail-open',
      () => cardActions.current.openPost(active),
      `[data-detail-anchor=${JSON.stringify(explorePostKey(active))}] img`
    ), []);
  const voteCard = useCallback((active: ExplorePost, score: 1 | -1) => {
    void cardActions.current.votePost(active, score);
  }, []);
  const favoriteCard = useCallback((active: ExplorePost) => {
    const { toggleFavorite, isFavorited } = cardActions.current;
    void toggleFavorite(active, isFavorited(active));
  }, []);

  // Stable, so a render does not detach and attach the grid again: attaching measures it, which
  // laid out every loaded card at once on the way back from a post.
  const gridRef = useCallback((element: HTMLDivElement | null) => {
    readGridRef.current = element;
    const detach = masonryRef(element);
    // React 19 calls the cleanup instead of re-invoking with null, so the node has to be dropped
    // here or the ref keeps a detached grid alive.
    return () => {
      readGridRef.current = null;
      detach?.();
    };
  }, [masonryRef, readGridRef]);

  const detail = ctl.selectedPost ? <ExploreOpenPost ctl={ctl} post={ctl.selectedPost} /> : null;

  // The grid stays mounted under an open post, so closing it shows the decoded tiles again.
  return (
    <>
      {detail}
      <div className={detail !== null ? 'kept-under-detail' : undefined}>
        <div className="page-chrome">
          <PageTitle
            icon={<TitleIcon className="page-title-icon" aria-hidden="true" />}
            count={ctl.countLabel}
            barAction={
              ctl.sort === 'subscribed' && !showsSubscriptionSetup(ctl, online) ? (
                <Link to="/app/settings/subscriptions" className="btn btn-link page-header-bar-action">
                  <Settings2 className="size-4" aria-hidden="true" />
                  Manage subscriptions
                </Link>
              ) : undefined
            }
          >
            {title}
          </PageTitle>
          <UpdateCard place="page" />
          <div className="row g-4">
            <div className="col-12">
              <div className="card bg-transparent text-foreground border-0 h-full content-shell-card">
                <div className="card-body">
                  {/* With History off there is nothing to search, only how to turn it on. */}
                  {isHistory && !ctl.readTrackingEnabled ? null : (
                    <ExploreSearchPanel ctl={ctl} narrowed={narrowed} />
                  )}
                  <ExploreFeedNotices ctl={ctl} />
                  {ctl.posts.length === 0 ? (
                    <ExploreFeedStatus
                      ctl={ctl}
                      online={online}
                      firstSubscriptionsLoad={firstSubscriptionsLoad}
                      syncProgress={syncProgress}
                      clearFilters={clearFilters}
                    />
                  ) : (
                    <ExploreFeedGrid
                      ctl={ctl}
                      days={feedDays}
                      selection={selection}
                      gridRef={gridRef}
                      onOpen={openCard}
                      onVote={voteCard}
                      onFavorite={favoriteCard}
                    />
                  )}
                  {noteWindow ? (
                    <PopularPeriodNote
                      window={noteWindow}
                      date={ctl.popularDate}
                      onAllTime={() => ctl.setPopularWindow('all')}
                      onNewest={() => ctl.setSort('new')}
                    />
                  ) : null}
                  {selection.active && !detail ? (
                    <SelectionBar
                      count={selectedStacks.length}
                      actions={selectionActions}
                      onSelectAll={() => selection.selectAll(stacks.map((stack) => explorePostKey(stack[0])))}
                      onCancel={selection.exit}
                    />
                  ) : null}
                  <ExploreReadFooter
                    posts={ctl.posts}
                    hasMore={ctl.hasMore}
                    readHidden={ctl.readHidden}
                    // Loading more of History must not move its posts back to the top either.
                    readTrackingEnabled={ctl.readTrackingEnabled && ctl.sort !== 'history'}
                    unreadOnly={ctl.unreadOnly}
                    loading={ctl.loading}
                    loadingStatus={olderStatus}
                    onLoadMore={ctl.loadMore}
                    onMarkLoadedRead={ctl.markLoadedRead}
                  />
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </>
  );
}
