import { Link, useNavigate } from '@tanstack/react-router';
import {
  ArrowUp,
  ArrowDown,
  ChevronLeft,
  ChevronRight,
  Compass,
  Heart,
  HeartOff,
  History,
  Rss,
  Settings2,
  Trash2
} from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { toast } from 'sonner';

import { notifyActionError } from './actionToast';
import { ExploreCard } from './ExploreCard';
import { ExploreDetailPanel } from './ExploreDetailPanel';
import { ExploreReadFooter } from './ExploreReadFooter';
import { isCurrentPeriod, periodLabel } from './popularPeriod';
import { PopularPeriodNote } from './PopularPeriodNote';
import { useRecentSearches } from './recentSearches';
import {
  normalizeSubscriptionSearch,
  groupFeedByDay,
  subscriptionReasons
} from './subscriptionFeed';
import { explorePostKey, useExploreController } from './useExploreController';
import { useSubscriptionProgress } from './useSubscriptionProgress';


import { LIBRARY_SITE_ID, type ExploreFeed, type ExplorePost, type ExploreSiteError, type ExploreSort, type ExploreWindow } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { EyeToggleIcon } from '@/components/icons/EyeToggleIcon';
import { WavyProgress } from '@/components/WavyProgress';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { gallerySourceIconForSite } from '@/features/library/gallerySourceIcons';
import { distributeIntoColumns, MIN_COLUMNS, THUMB_SIZE } from '@/features/library/masonry';
import { tagFilters } from '@/features/library/tagInputTokens';
import { TagSearchInput } from '@/features/library/TagSearchInput';
import { useScrolledPastRead } from '@/features/read-marks/useScrolledPastRead';
import { runBulk } from '@/features/selection/runBulk';
import { SelectionBar, type SelectionAction } from '@/features/selection/SelectionBar';
import { SelectionLayer } from '@/features/selection/SelectionLayer';
import { useGridSelection } from '@/features/selection/useGridSelection';
import { OfflineNotice } from '@/features/shell/OfflineNotice';
import { PageTitle } from '@/features/shell/PageTitle';
import {
  PanelChoice,
  PanelSection,
  PanelToggle,
  SearchPanel,
  type ActiveFilter,
  type FilterChip
} from '@/features/shell/SearchPanel';
import { scrollViewToTop } from '@/features/shell/viewReselect';
import { useDeviceProfile } from '@/hooks/device';
import { useExtraSettings, useSubscriptionTags, useUpdateSubscriptionTags } from '@/hooks/settings';
import { useOnline } from '@/lib/online';
import { useErrorToast } from '@/lib/useErrorToast';
import { transitionView } from '@/lib/viewTransitions';
import { useAppearanceStore } from '@/stores/appearanceStore';

const HOT_HELP =
  "Ranks each site's Hot picks together. Score is compared with other posts from the same site, then older posts lose rank.";

const SORTS: { value: ExploreSort; label: string; help?: string }[] = [
  { value: 'hot', label: 'Hot', help: HOT_HELP },
  { value: 'popular', label: 'Score' },
  { value: 'new', label: 'New' }
];

const WINDOWS: { value: ExploreWindow; label: string }[] = [
  { value: 'day', label: 'Day' },
  { value: 'week', label: 'Week' },
  { value: 'month', label: 'Month' },
  { value: 'year', label: 'Year' },
  { value: 'all', label: 'All time' }
];

const HISTORY_PERIODS: { value: ExploreWindow; label: string }[] = [
  { value: 'day', label: 'Last day' },
  { value: 'week', label: 'Last week' },
  { value: 'month', label: 'Last month' },
  { value: 'year', label: 'Last year' },
  { value: 'all', label: 'All time' }
];

/** Same measurement the gallery uses, so both grids break at the same widths. */
function useColumnCount(maxGridColumns: number) {
  const [columnCount, setColumnCount] = useState(MIN_COLUMNS);
  const measureRef = useCallback((element: HTMLDivElement | null) => {
    if (!element) return;
    const measure = (width: number) => {
      // Hidden under an open post the grid is 0 wide; its columns must stay as they are, or every
      // card moves to another column, and mounts again, on the way back.
      if (width === 0) return;
      const available = Math.max(MIN_COLUMNS, Math.floor(width / THUMB_SIZE));
      setColumnCount(maxGridColumns > 0 ? Math.min(available, maxGridColumns) : available);
    };
    measure(element.getBoundingClientRect().width);
    const observer = new ResizeObserver(([entry]) =>
      measure(entry.contentRect.width)
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [maxGridColumns]);
  return [columnCount, measureRef] as const;
}

/** How long a site that was reported offline stays quiet before it is reported again. */
const OFFLINE_TOAST_COOLDOWN_MS = 5 * 60_000;
const offlineToastShownAt = new Map<string, number>();

type ExploreController = ReturnType<typeof useExploreController>;

function useSiteErrorToasts(
  siteErrors: ExploreController['siteErrors'],
  retrySearch: ExploreController['retrySearch'],
  online: boolean
) {
  const navigate = useNavigate();
  // Read rather than depended on: reconnecting must not show again the errors of an offline search.
  const onlineRef = useRef(online);
  onlineRef.current = online;
  const retryRef = useRef(retrySearch);
  retryRef.current = retrySearch;
  const toastsRef = useRef(new Map<ExploreSiteError, string>());
  // A site that failed is named rather than silently dropped: an expired API key looks
  // exactly like "no results" otherwise. Each page adds its errors to the ones already shown.
  useEffect(() => {
    const toasts = toastsRef.current;
    for (const [siteError, id] of toasts) {
      if (siteErrors.includes(siteError)) continue;
      toast.dismiss(id);
      toasts.delete(siteError);
    }
    // Offline every site fails: the heading already says Offline, and saved results still show.
    if (!onlineRef.current) return;
    const now = Date.now();
    const shown = siteErrors.filter((siteError) => {
      if (toasts.has(siteError)) return false;
      if (siteError.code !== 'SITE_OFFLINE') return true;
      // A site that is down stays down for a while: every search and refresh would repeat it.
      const last = offlineToastShownAt.get(siteError.siteId);
      if (last !== undefined && now - last < OFFLINE_TOAST_COOLDOWN_MS) return false;
      offlineToastShownAt.set(siteError.siteId, now);
      return true;
    });
    for (const siteError of shown) {
      const id = `explore-site-error-${siteError.siteId}`;
      toast.error(`${siteError.siteName}: ${siteError.error}`, {
        id,
        duration: 10_000,
        action: { label: 'Retry search', onClick: () => void retryRef.current() },
        // An account cannot fix a site that is down.
        cancel:
          siteError.code === 'SITE_OFFLINE'
            ? undefined
            : { label: 'Check accounts', onClick: () => void navigate({ to: '/app/settings/accounts' }) }
      });
      toasts.set(siteError, id);
    }
  }, [siteErrors, navigate]);
  useEffect(() => {
    const toasts = toastsRef.current;
    return () => {
      for (const id of toasts.values()) toast.dismiss(id);
      toasts.clear();
    };
  }, []);
}

/** The period being shown, with arrows for bounded windows. */
function PeriodStepper({
  window,
  date,
  onStep
}: {
  window: ExploreWindow;
  date: string;
  onStep: ExploreController['stepPeriod'];
}) {
  return (
    <div
      className="btn-group panel-choice explore-period"
      role="group"
      aria-label="Score period"
    >
      {window !== 'all' && (
        <button
          type="button"
          className="btn btn-outline-light"
          onClick={() => onStep(-1)}
          aria-label={`Previous ${window}`}
          title={`Previous ${window}`}
        >
          <ChevronLeft aria-hidden="true" />
        </button>
      )}
      <span className="btn btn-outline-light explore-period-label">
        {periodLabel(window, date)}
      </span>
      {window !== 'all' && (
        <button
          type="button"
          className="btn btn-outline-light"
          onClick={() => onStep(1)}
          // There is nothing to show past the current period,
          // and a booru would answer an empty page for it.
          disabled={isCurrentPeriod(
            window,
            date
          )}
          aria-label={`Next ${window}`}
          title={`Next ${window}`}
        >
          <ChevronRight aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

/** Why there is nothing to show, once loading is over and no post was hidden as read. */
function EmptyFeedMessage({
  ctl,
  clearFilters
}: {
  ctl: ExploreController;
  clearFilters: ReactNode;
}) {
  if (ctl.sort === 'history' && !ctl.readTrackingEnabled) {
    return (
      <>
        History is off, so nothing is being kept here.{' '}
        <Link to="/app/settings/extra">Turn on History in Extra</Link>
      </>
    );
  }
  if (ctl.sort === 'history') {
    return 'Posts you scroll past or open in Explore, and files you open in the Gallery, show up here, newest first.';
  }
  if (ctl.sort === 'subscribed' && !ctl.hasSubscriptions) {
    return (
      <>
        Subscriptions collect new posts for tags you follow
        and from artists watched on FurAffinity.{' '}
        <Link to="/app/settings/subscriptions">
          Configure subscriptions
        </Link>
        .
      </>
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

export function ExploreView({
  feed
}: {
  feed?: ExploreFeed;
}) {
  const ctl = useExploreController({ feed });
  const firstSubscriptionsLoad =
    ctl.sort === 'subscribed' && ctl.posts.length === 0 && (ctl.loading || ctl.sitesLoading);
  const syncProgress = useSubscriptionProgress(firstSubscriptionsLoad);
  const recentSearches = useRecentSearches();
  const { maxGridColumns } = useExtraSettings();
  const subscriptionsAvailable = useDeviceProfile().data?.capabilities?.subscriptions !== false;
  const subscriptions = useSubscriptionTags();
  const addSubscription = useUpdateSubscriptionTags();
  const quick = useAppearanceStore((state) => state.quickActions.explore);
  useErrorToast(addSubscription.error);
  const online = useOnline();
  useSiteErrorToasts(ctl.siteErrors, ctl.retrySearch, online);
  const currentSearch = normalizeSubscriptionSearch(ctl.tagInput);
  // Subscriptions and History are feeds of their own; a search does not apply to them.
  const isFeed = ctl.sort === 'subscribed' || ctl.sort === 'history';
  const [title, TitleIcon] =
    ctl.sort === 'subscribed'
      ? (['Subscriptions', Rss] as const)
      : ctl.sort === 'history'
        ? (['History', History] as const)
        : (['Explore', Compass] as const);
  // Loaded so far: a booru search has no total to quote.
  const count = `${ctl.posts.length}${ctl.hasMore ? '+' : ''} ${ctl.posts.length === 1 && !ctl.hasMore ? 'post' : 'posts'}`;
  const enabledSites = ctl.searchableSites.filter(
    (site) => !ctl.disabledSiteIds.has(site.id)
  ).length;
  const query = ctl.tagInput.trim();
  const isHistory = ctl.sort === 'history';
  const narrowed: ActiveFilter[] = [
    ...(isFeed ? [] : tagFilters(query, ctl.searchNow)),
    ...(isHistory ? tagFilters(ctl.historyTagInput.trim(), ctl.searchHistoryNow) : []),
    ...(isHistory && ctl.historyPeriod !== 'all'
      ? [{
          key: 'period',
          label: HISTORY_PERIODS.find(({ value }) => value === ctl.historyPeriod)?.label ?? '',
          clear: () => ctl.setHistoryPeriod('all')
        }]
      : []),
    ...(enabledSites < ctl.searchableSites.length
      ? [{
          key: 'sites',
          label: `${enabledSites} of ${ctl.searchableSites.length} sites`,
          clear: ctl.enableAllSites
        }]
      : []),
    ...(ctl.unreadOnly
      ? [{ key: 'unread', label: 'Unread only', clear: ctl.toggleUnreadOnly }]
      : [])
  ];
  const clearFilters = narrowed.length > 0 ? (
    <button
      type="button"
      className="btn btn-outline-light btn-sm mt-2"
      onClick={() => narrowed.forEach((filter) => filter.clear())}
    >
      Clear filters
    </button>
  ) : null;
  const searchSubscribed = subscriptions.data?.tags.includes(currentSearch) ?? false;
  const canSubscribe = Boolean(currentSearch) && !isFeed;
  const subscribeProps = {
    // PUT replaces the whole list: never send it before the list has loaded.
    disabled: !subscriptionsAvailable || !subscriptions.isSuccess || searchSubscribed || addSubscription.isPending,
    title: subscriptionsAvailable ? undefined : 'Subscriptions are not available in this development build.',
    onClick: () => addSubscription.mutate([...(subscriptions.data?.tags ?? []), currentSearch])
  };
  const sortLabel = SORTS.find(({ value }) => value === ctl.sort)?.label;
  const filters: FilterChip[] = [
    ...narrowed,
    ...(isFeed
      ? []
      : [{
          key: 'order',
          label: ctl.sort === 'popular'
            ? `Order: ${sortLabel} · ${WINDOWS.find(({ value }) => value === ctl.popularWindow)?.label.toLowerCase()}`
            : `Order: ${sortLabel}`,
          clear: ctl.sort === 'new' ? undefined : () => ctl.setSort('new')
        }])
  ];
  const [columnCount, masonryRef] = useColumnCount(maxGridColumns);
  // Scrolling History must not move its posts back to the top.
  const readGridRef = useScrolledPastRead(
    'post',
    ctl.readTrackingEnabled && ctl.sort !== 'history' && !ctl.selectedPost,
    ctl.posts.length,
    columnCount
  );

  // Gelbooru-style APIs send a post's parent and never say whether a post
  // *has* children, so a parent looks like a lone post. Siblings are uploaded
  // together and land on the same page, so a post another one on screen calls
  // its parent is one — no request, and never a guess.
  const parentIdsOnScreen = useMemo(
    () =>
      new Set(
        ctl.posts
          .map((post) => post.parentId)
          .filter((id): id is string => Boolean(id))
      ),
    [ctl.posts]
  );

  const stacks = ctl.stacks;
  const stackByFirstKey = useMemo(
    () => new Map(stacks.map((stack) => [explorePostKey(stack[0]), stack])),
    [stacks]
  );

  // Subscriptions read like a photo timeline: one grid per day, under its date.
  const feedDays = useMemo(() => {
    const heads = stacks.map((stack) => stack[0]);
    const days = ctl.sort === 'subscribed'
      ? groupFeedByDay(heads)
      : [{ key: null, monthLabel: null, dayLabel: null, posts: heads }];
    return days.map((day) => ({
      ...day,
      columns: distributeIntoColumns(day.posts, columnCount, (post) =>
        post.previewUrl && post.width && post.height
          ? post.width / post.height
          : null
      )
    }));
  }, [stacks, columnCount, ctl.sort]);

  const confirm = useConfirm();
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
  const selectedHeads = selectedStacks.map((stack) => stack[0]);
  // History only takes entries out; favorites and votes stay on the post itself.
  const onSite = ctl.sort === 'history' ? [] : selectedHeads.filter((post) => post.siteId !== LIBRARY_SITE_ID);
  const favoritable = onSite.filter((post) => ctl.siteById.get(post.siteId)?.canFavorite);
  const votable = onSite.filter((post) => ctl.siteById.get(post.siteId)?.canVote);
  const selectionActions: SelectionAction[] = [
    ...(favoritable.some((post) => !ctl.isFavorited(post))
      ? [{
          key: 'favorite',
          label: 'Favorite',
          icon: Heart,
          run: () => runBulk('Favorited', favoritable.filter((post) => !ctl.isFavorited(post)), async (post) => {
            if (!(await ctl.toggleFavorite(post, false))) throw new Error(`${post.siteName} did not take the favorite`);
          })
        }]
      : []),
    ...(favoritable.some(ctl.isFavorited)
      ? [{
          key: 'unfavorite',
          label: 'Unfavorite',
          icon: HeartOff,
          danger: true,
          run: async () => {
            const targets = favoritable.filter(ctl.isFavorited);
            const sure = await confirm(
              `Unfavorite ${targets.length} ${targets.length === 1 ? 'post' : 'posts'}? Their saved copies leave the library.`,
              { confirmLabel: 'Unfavorite', destructive: true }
            );
            if (!sure) return 'keep';
            await runBulk('Unfavorited', targets, async (post) => {
              if (!(await ctl.toggleFavorite(post, true))) throw new Error(`${post.siteName} did not drop the favorite`);
            });
          }
        }]
      : []),
    ...([1, -1] as const).flatMap((score) =>
      votable.some((post) => ctl.voteOf(post) !== score)
        ? [{
            key: score === 1 ? 'vote-up' : 'vote-down',
            label: score === 1 ? 'Vote up' : 'Vote down',
            icon: score === 1 ? ArrowUp : ArrowDown,
            run: () => runBulk(score === 1 ? 'Voted up' : 'Voted down', votable.filter((post) => ctl.voteOf(post) !== score), async (post) => {
              if (!(await ctl.votePost(post, score))) throw new Error(`${post.siteName} did not take the vote`);
            })
          }]
        : []
    ),
    ...(ctl.sort === 'history'
      ? [{
          key: 'remove-history',
          label: 'Remove from History',
          icon: Trash2,
          danger: true,
          run: async () => {
            const count = selectedStacks.length;
            const sure = await confirm(
              `Remove ${count} ${count === 1 ? 'post' : 'posts'} from History? They count as unread again.`,
              { confirmLabel: 'Remove', destructive: true }
            );
            if (!sure) return 'keep';
            try {
              await ctl.removeFromHistory(selectedStacks.flat());
              toast.success(`Removed ${count} from History`);
            } catch (error) {
              notifyActionError('Could not remove the posts from History', error);
            }
          }
        }]
      : [])
  ];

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
        sourceIcon={(active) => {
          if (active.siteId === LIBRARY_SITE_ID) {
            return { key: 'local', label: active.siteName, iconUrl: null };
          }
          const site = ctl.siteById.get(active.siteId);
          return gallerySourceIconForSite(site ?? {
            id: active.siteId,
            name: active.siteName,
            presetKey: active.engine,
            baseUrl: active.sourceUrl
          });
        }}
        subscriptionReasons={(active) => ctl.sort === 'subscribed' ? subscriptionReasons(active, ctl.subscribedTags, ctl.subscribedPools, ctl.subscriptionAliases) : null}
        onOpen={openCard}
        onVote={voteCard}
        onFavorite={favoriteCard}
      />
    );
  };

  let detail: React.ReactNode = null;
  if (ctl.selectedPost) {
    const post = ctl.selectedPost;
    const key = explorePostKey(post);
    detail = (
      <ExploreDetailPanel
        post={post}
        prevPost={ctl.prevPost}
        nextPost={ctl.nextPost}
        prevPreview={ctl.prevPreview}
        nextPreview={ctl.nextPreview}
        supportsVote={ctl.siteById.get(post.siteId)?.supportsVote ?? false}
        canVote={ctl.siteById.get(post.siteId)?.canVote ?? false}
        canFavorite={ctl.siteById.get(post.siteId)?.canFavorite ?? false}
        favorited={ctl.isFavorited(post)}
        voted={ctl.voteOf(post)}
        voteBusy={ctl.pendingVoteKeys.has(key)}
        favoriteBusy={ctl.pendingFavoriteKey === key}
        backLabel={ctl.backLabel}
        hasPrev={ctl.hasPrev}
        hasNext={ctl.hasNext}
        onGoRelative={ctl.goRelative}
        onClose={ctl.closeDetail}
        onVote={(score) => void ctl.votePost(post, score)}
        onFavorite={() => void ctl.toggleFavorite(post, ctl.isFavorited(post))}
        onSelectTag={(tag, category) => void ctl.selectTag(tag, category)}
        onOpenRelated={ctl.openExcursion}
      />
    );
  }

  // The grid stays mounted under an open post, so closing it shows the decoded tiles again.
  return (
    <>
      {detail}
      <div className={detail !== null ? 'kept-under-detail' : undefined}>
        <div className="page-chrome">
          <PageTitle
            icon={<TitleIcon className="page-title-icon" aria-hidden="true" />}
            count={ctl.posts.length > 0 ? count : undefined}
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
                  <SearchPanel
                      dismissed={Boolean(ctl.selectedPost)}
                      title={
                        isHistory
                          ? 'Search History'
                          : isFeed
                            ? 'Filter this feed'
                            : 'Search and filter Explore'
                      }
                      actions={
                        (canSubscribe && quick !== 'subscribe') || (ctl.readTrackingEnabled && !isHistory && quick !== 'unread') ? (
                          <div className="panel-pills">
                            {canSubscribe && quick !== 'subscribe' ? (
                              <button
                                type="button"
                                className="btn btn-outline-light panel-pill"
                                {...subscribeProps}
                              >
                                <Rss aria-hidden="true" />
                                {searchSubscribed ? 'Subscribed' : 'Subscribe'}
                              </button>
                            ) : null}
                            {ctl.readTrackingEnabled && !isHistory && quick !== 'unread' ? (
                              <PanelToggle
                                pressed={ctl.unreadOnly}
                                onToggle={ctl.toggleUnreadOnly}
                                icon={<EyeToggleIcon slashed={ctl.unreadOnly} />}
                              >
                                Unread only
                              </PanelToggle>
                            ) : null}
                          </div>
                        ) : null
                      }
                      floatingActions={
                        quick === 'unread' && ctl.readTrackingEnabled && !isHistory ? (
                          <button
                            type="button"
                            className="search-lens-action"
                            aria-label="Unread only"
                            title="Unread only"
                            aria-pressed={ctl.unreadOnly}
                            onClick={ctl.toggleUnreadOnly}
                          >
                            <EyeToggleIcon slashed={ctl.unreadOnly} />
                          </button>
                        ) : quick === 'subscribe' && canSubscribe ? (
                          <button
                            type="button"
                            className="search-lens-action"
                            aria-label={searchSubscribed ? 'Subscribed' : 'Subscribe'}
                            {...subscribeProps}
                            title={subscribeProps.title ?? (searchSubscribed ? 'Subscribed' : 'Subscribe')}
                          >
                            <Rss aria-hidden="true" />
                          </button>
                        ) : undefined
                      }
                      filters={filters}
                      search={
                        isHistory ? (
                          <TagSearchInput
                            id="history-tag-search"
                            scope="vocabulary"
                            value={ctl.historyTagInput}
                            onChange={ctl.setHistoryTagInput}
                            onClear={() => ctl.searchHistoryNow('')}
                            onPick={ctl.searchHistoryNow}
                            onSubmit={() => ctl.searchHistoryNow(ctl.historyTagInput)}
                            placeholder="tags"
                          />
                        ) : isFeed ? undefined : (
                          <TagSearchInput
                            id="explore-tag-search"
                            scope="vocabulary"
                            value={ctl.tagInput}
                            onChange={ctl.setTagInput}
                            onClear={() => ctl.searchNow('')}
                            onPick={ctl.searchNow}
                            onSubmit={ctl.submitSearch}
                            recent={recentSearches}
                            placeholder="tags · ~either · -not · score:>5"
                          />
                        )
                      }
                    >
                      <PanelSection
                        label="Sites"
                        aside={
                          ctl.searchableSites.length > 0
                            ? `${enabledSites} of ${ctl.searchableSites.length}`
                            : undefined
                        }
                      >
                        {ctl.searchableSites.length === 0 ? (
                          <p className="text-muted-foreground text-sm">
                            No searchable sites yet.{' '}
                            <Link to="/app/settings/accounts">Configure accounts</Link>
                          </p>
                        ) : (
                          <div className="panel-pills">
                            {ctl.searchableSites.map((site) => (
                              <PanelToggle
                                key={site.id}
                                pressed={!ctl.disabledSiteIds.has(site.id)}
                                onToggle={() => ctl.toggleSite(site.id)}
                                icon={<SiteLogo url={site.baseUrl} className="panel-pill-logo" />}
                              >
                                {site.name}
                              </PanelToggle>
                            ))}
                          </div>
                        )}
                      </PanelSection>
                      {isHistory ? (
                        <PanelSection label="Read in">
                          <PanelChoice
                            label="Read in"
                            value={ctl.historyPeriod}
                            options={HISTORY_PERIODS}
                            onChange={ctl.setHistoryPeriod}
                          />
                        </PanelSection>
                      ) : null}
                      {isFeed ? null : (
                        <PanelSection label="Order by">
                          <PanelChoice
                            label="Order by"
                            value={ctl.sort}
                            options={SORTS}
                            onChange={ctl.setSort}
                          />
                          {ctl.sort === 'popular' ? (
                            <>
                              <PanelChoice
                                label="Score time window"
                                value={ctl.popularWindow}
                                options={WINDOWS}
                                onChange={ctl.setPopularWindow}
                              />
                              <PeriodStepper
                                window={ctl.popularWindow}
                                date={ctl.popularDate}
                                onStep={ctl.stepPeriod}
                              />
                            </>
                          ) : null}
                        </PanelSection>
                      )}
                    </SearchPanel>
                  )}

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
                  {ctl.posts.length === 0 &&
                  ctl.readHidden &&
                  !ctl.loading &&
                  !ctl.sitesLoading ? (
                    <p className="text-muted-foreground py-5 text-center">
                      {ctl.hasMore
                        ? 'Everything loaded so far was already read.'
                        : 'You have read everything this search has.'}
                    </p>
                  ) : ctl.posts.length === 0 &&
                    (ctl.loading || ctl.sitesLoading) ? (
                    <div
                      className="explore-loading text-muted-foreground"
                      role="status"
                    >
                      {firstSubscriptionsLoad ? (
                        <>
                          {/* Until the sync counts searches (sites loading, searches being
                              prepared, the watchlist syncing) how much is left is unknown. */}
                          <WavyProgress
                            read={syncProgress?.read}
                            total={syncProgress?.total}
                            label="Reading your searches"
                          />
                          <span>
                            {syncProgress ? 'Reading your searches…' : 'Loading posts…'}
                          </span>
                          {syncProgress && (
                            <span className="text-sm">
                              {syncProgress.read} of {syncProgress.total}
                            </span>
                          )}
                        </>
                      ) : (
                        <>
                          <WavyProgress label="Loading images" />
                          Loading images…
                        </>
                      )}
                    </div>
                  ) : ctl.posts.length === 0 && !online && ctl.sort !== 'history' ? (
                    <OfflineNotice className="explore-empty text-muted-foreground" />
                  ) : ctl.posts.length === 0 ? (
                    <p className="explore-empty text-muted-foreground">
                      <EmptyFeedMessage ctl={ctl} clearFilters={clearFilters} />
                    </p>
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
