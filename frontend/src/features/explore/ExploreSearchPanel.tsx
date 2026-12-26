import { Link } from '@tanstack/react-router';
import { ChevronLeft, ChevronRight, Rss } from 'lucide-react';

import { isCurrentPeriod, periodLabel } from './popularPeriod';
import { useRecentSearches } from './recentSearches';
import { normalizeSubscriptionSearch } from './subscriptionFeed';
import type { ExploreController } from './useExploreController';

import type { ExploreSort, ExploreWindow } from '@/api';
import { EyeToggleIcon } from '@/components/icons/EyeToggleIcon';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { tagFilters } from '@/features/library/tagInputTokens';
import { TagSearchInput } from '@/features/library/TagSearchInput';
import {
  PanelChoice,
  PanelSection,
  PanelToggle,
  SearchPanel,
  type ActiveFilter,
  type FilterChip
} from '@/features/shell/SearchPanel';
import { SetupTip } from '@/features/shell/SetupTip';
import { useDeviceProfile } from '@/hooks/device';
import { useSubscriptionTags, useUpdateSubscriptionTags } from '@/hooks/settings';
import { useErrorToast } from '@/lib/useErrorToast';
import { useAppearanceStore, type QuickActions } from '@/stores/appearanceStore';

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

/** Subscriptions and History are feeds of their own; a search does not apply to them. */
export const isExploreFeed = (sort: ExploreSort) => sort === 'subscribed' || sort === 'history';

export function enabledSiteCount(ctl: ExploreController) {
  return ctl.searchableSites.filter((site) => !ctl.disabledSiteIds.has(site.id)).length;
}

/** What narrows the posts shown, each with how to undo it. */
export function exploreNarrowing(ctl: ExploreController): ActiveFilter[] {
  const isHistory = ctl.sort === 'history';
  const enabledSites = enabledSiteCount(ctl);
  return [
    ...(isExploreFeed(ctl.sort) ? [] : tagFilters(ctl.tagInput.trim(), ctl.searchNow)),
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
}

function orderChip(ctl: ExploreController): FilterChip {
  const sortLabel = SORTS.find(({ value }) => value === ctl.sort)?.label;
  return {
    key: 'order',
    label: ctl.sort === 'popular'
      ? `Order: ${sortLabel} · ${WINDOWS.find(({ value }) => value === ctl.popularWindow)?.label.toLowerCase()}`
      : `Order: ${sortLabel}`,
    clear: ctl.sort === 'new' ? undefined : () => ctl.setSort('new')
  };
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
          disabled={isCurrentPeriod(window, date)}
          aria-label={`Next ${window}`}
          title={`Next ${window}`}
        >
          <ChevronRight aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

/** Following the current search as a subscription, from the panel or the search field. */
function useSubscribeToSearch(ctl: ExploreController) {
  const subscriptionsAvailable = useDeviceProfile().data?.capabilities?.subscriptions !== false;
  const subscriptions = useSubscriptionTags();
  const addSubscription = useUpdateSubscriptionTags();
  useErrorToast(addSubscription.error);
  const currentSearch = normalizeSubscriptionSearch(ctl.tagInput);
  const subscribed = subscriptions.data?.tags.includes(currentSearch) ?? false;
  return {
    subscribed,
    canSubscribe: Boolean(currentSearch) && !isExploreFeed(ctl.sort),
    buttonProps: {
      // PUT replaces the whole list: never send it before the list has loaded.
      disabled: !subscriptionsAvailable || !subscriptions.isSuccess || subscribed || addSubscription.isPending,
      title: subscriptionsAvailable ? undefined : 'Subscriptions are not available in this development build.',
      onClick: () => addSubscription.mutate([...(subscriptions.data?.tags ?? []), currentSearch])
    }
  };
}

type Subscribe = ReturnType<typeof useSubscribeToSearch>;
type Quick = QuickActions['explore'];

// Plain functions rather than components: SearchPanel leaves out the slot of an empty node.
function panelActions(ctl: ExploreController, subscribe: Subscribe, quick: Quick) {
  const showSubscribe = subscribe.canSubscribe && quick !== 'subscribe';
  const showUnread = ctl.readTrackingEnabled && ctl.sort !== 'history' && quick !== 'unread';
  if (!showSubscribe && !showUnread) return null;
  return (
    <div className="panel-pills">
      {showSubscribe ? (
        <button
          type="button"
          className="btn btn-outline-light panel-pill"
          {...subscribe.buttonProps}
        >
          <Rss aria-hidden="true" />
          {subscribe.subscribed ? 'Subscribed' : 'Subscribe'}
        </button>
      ) : null}
      {showUnread ? (
        <PanelToggle
          pressed={ctl.unreadOnly}
          onToggle={ctl.toggleUnreadOnly}
          icon={<EyeToggleIcon slashed={ctl.unreadOnly} />}
        >
          Unread only
        </PanelToggle>
      ) : null}
    </div>
  );
}

/** The quick action the appearance settings put in the search field itself. */
function floatingAction(ctl: ExploreController, subscribe: Subscribe, quick: Quick) {
  if (quick === 'unread' && ctl.readTrackingEnabled && ctl.sort !== 'history') {
    return (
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
    );
  }
  if (quick === 'subscribe' && subscribe.canSubscribe) {
    const label = subscribe.subscribed ? 'Subscribed' : 'Subscribe';
    return (
      <button
        type="button"
        className="search-lens-action"
        aria-label={label}
        {...subscribe.buttonProps}
        title={subscribe.buttonProps.title ?? label}
      >
        <Rss aria-hidden="true" />
      </button>
    );
  }
  return undefined;
}

function SearchField({ ctl }: { ctl: ExploreController }) {
  const recentSearches = useRecentSearches();
  if (ctl.sort === 'history') {
    return (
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
    );
  }
  return (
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
  );
}

function SitesSection({ ctl }: { ctl: ExploreController }) {
  const enabledSites = enabledSiteCount(ctl);
  return (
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
  );
}

function OrderSection({ ctl }: { ctl: ExploreController }) {
  return (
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
  );
}

/** Search, sites and order of Explore, or the filters of the Subscriptions and History feeds. */
export function ExploreSearchPanel({
  ctl,
  narrowed
}: {
  ctl: ExploreController;
  narrowed: ActiveFilter[];
}) {
  const subscribe = useSubscribeToSearch(ctl);
  const quick = useAppearanceStore((state) => state.quickActions.explore);
  const isHistory = ctl.sort === 'history';
  const isFeed = isExploreFeed(ctl.sort);
  return (
    <SearchPanel
      dismissed={Boolean(ctl.selectedPost)}
      title={
        isHistory
          ? 'Search History'
          : isFeed
            ? 'Filter this feed'
            : 'Search and filter Explore'
      }
      actions={panelActions(ctl, subscribe, quick)}
      floatingActions={floatingAction(ctl, subscribe, quick)}
      filters={isFeed ? narrowed : [...narrowed, orderChip(ctl)]}
      search={isFeed && !isHistory ? undefined : <SearchField ctl={ctl} />}
    >
      <SitesSection ctl={ctl} />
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
      {isFeed ? null : <OrderSection ctl={ctl} />}
      {!isFeed && ctl.suggestBlacklist && ctl.searchableSites.length > 0 ? <SetupTip name="blacklist" /> : null}
    </SearchPanel>
  );
}
