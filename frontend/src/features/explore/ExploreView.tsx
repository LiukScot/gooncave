import { Link } from '@tanstack/react-router';
import { Settings2 } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef } from 'react';

import { ExploreCard } from './ExploreCard';
import { ExploreFeedNotices, ExploreFeedStatus } from './ExploreFeedStatus';
import { feedDaysOf, feedTitle, loadedCount, parentIdsOf, postSourceIcon } from './exploreGrid';
import { ExploreOpenPost } from './ExploreOpenPost';
import { ExploreReadFooter } from './ExploreReadFooter';
import { exploreNarrowing, ExploreSearchPanel } from './ExploreSearchPanel';
import { PopularPeriodNote } from './PopularPeriodNote';
import { subscriptionReasons } from './subscriptionFeed';
import { useColumnCount } from './useColumnCount';
import { explorePostKey, useExploreController } from './useExploreController';
import { useExploreSelectionActions } from './useExploreSelectionActions';
import { useSiteErrorToasts } from './useSiteErrorToasts';
import { useSubscriptionProgress } from './useSubscriptionProgress';

import type { ExploreFeed, ExplorePost } from '@/api';
import { useScrolledPastRead } from '@/features/read-marks/useScrolledPastRead';
import { SelectionBar } from '@/features/selection/SelectionBar';
import { SelectionLayer } from '@/features/selection/SelectionLayer';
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
  const syncProgress = useSubscriptionProgress(firstSubscriptionsLoad);
  const { maxGridColumns } = useExtraSettings();
  const online = useOnline();
  useSiteErrorToasts(ctl.siteErrors, ctl.retrySearch, online);
  const [title, TitleIcon] = feedTitle(ctl.sort);
  const isHistory = ctl.sort === 'history';
  const narrowed = exploreNarrowing(ctl);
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

  const parentIdsOnScreen = useMemo(() => parentIdsOf(ctl.posts), [ctl.posts]);

  const stacks = ctl.stacks;
  const stackByFirstKey = useMemo(
    () => new Map(stacks.map((stack) => [explorePostKey(stack[0]), stack])),
    [stacks]
  );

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

  const renderCard = (post: ExplorePost) => {
    const key = explorePostKey(post);
    return (
      <ExploreCard
        key={key}
        selectKey={key}
        selected={selection.selected.has(key)}
        posts={stackByFirstKey.get(key) ?? [post]}
        hasRelations={(active) => Boolean(active.parentId) || active.hasChildren || parentIdsOnScreen.has(active.remoteId)}
        supportsVote={(active) => ctl.siteById.get(active.siteId)?.canVote ?? false}
        canFavorite={(active) => ctl.siteById.get(active.siteId)?.canFavorite ?? false}
        favorited={ctl.isFavorited}
        voted={ctl.voteOf}
        voteBusy={(active) => ctl.pendingVoteKeys.has(explorePostKey(active))}
        favoriteBusy={(active) => ctl.pendingFavoriteKey === explorePostKey(active)}
        sourceIcon={(active) => postSourceIcon(active, ctl.siteById.get(active.siteId))}
        subscriptionReasons={(active) => ctl.sort === 'subscribed' ? subscriptionReasons(active, ctl.subscribedTags, ctl.subscribedPools, ctl.subscriptionAliases) : null}
        onOpen={openCard}
        onVote={voteCard}
        onFavorite={favoriteCard}
      />
    );
  };

  const detail = ctl.selectedPost ? <ExploreOpenPost ctl={ctl} post={ctl.selectedPost} /> : null;

  // The grid stays mounted under an open post, so closing it shows the decoded tiles again.
  return (
    <>
      {detail}
      <div className={detail !== null ? 'kept-under-detail' : undefined}>
        <div className="page-chrome">
          <PageTitle
            icon={<TitleIcon className="page-title-icon" aria-hidden="true" />}
            count={loadedCount(ctl.posts.length, ctl.hasMore)}
            barAction={
              ctl.sort === 'subscribed' ? (
                <Link to="/app/settings/subscriptions" className="btn btn-link page-header-bar-action">
                  <Settings2 className="size-4" aria-hidden="true" />
                  Manage subscriptions
                </Link>
              ) : undefined
            }
          >
            {title}
          </PageTitle>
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
                    <div
                      {...selection.gridProps}
                      ref={gridRef}
                    >
                      {feedDays.map((day) => (
                        // Its first post never changes as pages are appended, so the key holds.
                        <section key={explorePostKey(day.posts[0])} className="explore-feed-day">
                          {day.monthLabel ? <h2 className="explore-feed-month-title">{day.monthLabel}</h2> : null}
                          {day.dayLabel ? <h3 className="explore-feed-day-title">{day.dayLabel}</h3> : null}
                          <div className="gallery-masonry">
                            <SelectionLayer selected={selection.selected} />
                            {day.columns.map((column, columnIndex) => (
                              <div key={columnIndex} className="gallery-masonry-column">
                                {column.map(renderCard)}
                              </div>
                            ))}
                          </div>
                        </section>
                      ))}
                    </div>
                  )}
                  {ctl.sort === 'popular' &&
                  ctl.popularWindow !== 'all' &&
                  ctl.tagQuery.trim() &&
                  !ctl.hasMore &&
                  !ctl.loading &&
                  !ctl.sitesLoading ? (
                    <PopularPeriodNote
                      window={ctl.popularWindow}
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
