import { Link, useNavigate } from '@tanstack/react-router';
import { useState } from 'react';
import { toast } from 'sonner';

import { ListGroup, ListItem, ListTextEditor, offerUndo, PILL_ROWS } from './EditableList';
import { useSubscriptionFilter } from './useSubscriptionFilter';

import type { BooruSite, PoolSubscription } from '@/api';
import { HelpPopover } from '@/components/HelpPopover';
import { RemoteImage } from '@/features/explore/RemoteImage';
import { normalizeSubscriptionSearch } from '@/features/explore/subscriptionFeed';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { TagSearchInput } from '@/features/library/TagSearchInput';
import {
  PanelSection,
  PanelToggle,
  SearchPanel
} from '@/features/shell/SearchPanel';
import { useBooruSites } from '@/hooks/booru-sites';
import {
  useAddSubscriptionTag,
  useArtistSubscriptionMutation,
  usePoolSubscriptionMutation,
  useSubscriptionPools,
  useSubscriptions,
  useUpdateSubscriptionTags
} from '@/hooks/settings';
import { useErrorToast } from '@/lib/useErrorToast';
import { useExploreUiStore } from '@/stores/exploreUiStore';

// Rows of pool covers shown whole before Show more.
const COVER_ROWS = 3;

const HELP =
  "Searches, artists and pools are stored in GoonCave and run on every configured booru. Spaces and operators such as score:>10 are kept. A single name that is an artist is followed as one: it is also synced both ways with each FurAffinity account’s watchlist, so following or unfollowing on either side is copied to the other. Other tags are never followed on FurAffinity.";

const rows = (value: string): string[] =>
  value
    .split(/\r?\n/)
    .map((entry) => entry.trim())
    .filter(Boolean);

/** The logo of each site where a followed entry has results. */
function SiteLogos({ sites }: { sites: BooruSite[] }) {
  return (
    <span className="subscription-item-origin">
      {sites.map((site) => (
        <span key={site.id} role="img" aria-label={site.name}>
          <SiteLogo url={site.baseUrl} className="subscription-item-logo" />
        </span>
      ))}
    </span>
  );
}

function PoolLink({
  pool,
  sites,
  onOpen
}: {
  pool: PoolSubscription;
  /** The pool's own site, for its logo. */
  sites: BooruSite[];
  onOpen: () => void;
}) {
  const cover = <span className="subscription-cover" />;
  return (
    <Link
      className="subscription-item-open"
      to="/app/pool"
      search={{ site: pool.siteId, pool: pool.poolId }}
      onClick={onOpen}
    >
      {pool.coverUrl ? (
        <RemoteImage
          src={pool.coverUrl}
          alt=""
          className="subscription-cover"
          loading="lazy"
          decoding="async"
          // danbooru's CDN answers 403 without a Referer; `origin`
          // sends the host and never the path.
          referrerPolicy="origin"
          fallback={cover}
        />
      ) : (
        cover
      )}
      <span className="subscription-item-title">{pool.name}</span>
      <span className="subscription-item-meta">
        <SiteLogos sites={sites} /> {pool.siteName} · {pool.postCount}{' '}
        {pool.postCount === 1 ? 'page' : 'pages'}
      </span>
    </Link>
  );
}

/** The list's place when it shows nothing: the filters hide everything, or nothing is followed. */
function NothingShown({ filtered, loading }: { filtered: boolean; loading: boolean }) {
  if (filtered) {
    return <p className="text-muted-foreground text-sm mb-3">Nothing followed matches these filters.</p>;
  }
  if (loading) return null;
  return (
    <p className="text-muted-foreground text-sm mb-3">
      Nothing followed yet. Type a search or an artist name above, hit
      Subscribe next to a search in Explore, or open a comic or a pool and
      hit Subscribe at the top.
    </p>
  );
}

function Subscriptions() {
  const subscriptions = useSubscriptions();
  const updateTags = useUpdateSubscriptionTags();
  useErrorToast(updateTags.error);
  const addTag = useAddSubscriptionTag();
  useErrorToast(addTag.error);
  const setPendingSearch = useExploreUiStore((state) => state.setPendingSearch);
  const setPoolOrigin = useExploreUiStore((state) => state.setPoolOrigin);
  const navigate = useNavigate();
  const tags = subscriptions.data?.tags ?? [];
  const artists = subscriptions.data?.artists ?? [];
  const siteHits = subscriptions.data?.siteHits ?? {};
  const sites = (useBooruSites().data ?? []).filter((site) => site.enabled);
  const artistErrors = subscriptions.data?.artistErrors ?? [];
  const poolQuery = useSubscriptionPools();
  const pools = poolQuery.data?.pools ?? [];
  const followPool = usePoolSubscriptionMutation(true);
  const unfollowPool = usePoolSubscriptionMutation(false);
  const followArtist = useArtistSubscriptionMutation(true);
  const unfollowArtist = useArtistSubscriptionMutation(false);
  useErrorToast(followArtist.error ?? unfollowArtist.error);
  useErrorToast(subscriptions.error);
  useErrorToast(poolQuery.error);
  useErrorToast(
    artistErrors.length
      ? `${artistErrors.map((failure) => failure.siteName).join(', ')} watchlist not synced. Your changes are kept for the next sync.`
      : null,
    { action: { label: 'Accounts', onClick: () => void navigate({ to: '/app/settings/accounts' }) } }
  );
  const filter = useSubscriptionFilter({
    tags,
    artists,
    artistSearches: new Set(subscriptions.data?.artistSearches ?? []),
    pools,
    siteHits,
    sites
  });
  const { shown } = filter;
  const sitesOf = (entry: string) => sites.filter((site) => siteHits[entry]?.includes(site.id));
  const [newSearch, setNewSearch] = useState('');
  const normalizedNew = normalizeSubscriptionSearch(newSearch);
  const alreadyFollowed =
    tags.includes(normalizedNew) || artists.includes(normalizedNew);

  const save = async (next: string[]) => {
    try {
      await updateTags.mutateAsync(next);
      return true;
    } catch {
      // The mutation error is shown under the list.
      return false;
    }
  };

  // A failure is shown as a toast (useErrorToast above), and the typed text stays.
  const add = () => {
    if (!normalizedNew || alreadyFollowed) return;
    addTag.mutate({ search: normalizedNew }, { onSuccess: () => setNewSearch('') });
  };

  const remove = async (search: string) => {
    const before = tags;
    if (!(await save(tags.filter((tag) => tag !== search)))) return;
    offerUndo(`Unsubscribed from “${search}”`, () => save(before));
  };

  const removePool = async (pool: PoolSubscription) => {
    const target = { siteId: pool.siteId, poolId: pool.poolId };
    try {
      await unfollowPool.mutateAsync(target);
    } catch (error) {
      toast.error((error as Error).message);
      return;
    }
    offerUndo(`Unsubscribed from ${pool.name}`, () => followPool.mutateAsync(target));
  };

  const removeArtist = async (artist: string) => {
    try {
      await unfollowArtist.mutateAsync(artist);
    } catch {
      // The mutation error is shown under the list.
      return;
    }
    offerUndo(`Unfollowed ${artist}`, () => followArtist.mutateAsync(artist));
  };

  const openSearch = (search: string) => {
    setPendingSearch(search);
    void navigate({ to: '/app/explore', search: { post: undefined } });
  };

  const searchItem = (search: string) => (
    <ListItem
      key={search}
      className="subscription-pill"
      removeLabel={`Unsubscribe from ${search}`}
      removeDisabled={updateTags.isPending}
      onRemove={() => void remove(search)}
      open={
        <button type="button" className="subscription-item-open" onClick={() => openSearch(search)}>
          <SiteLogos sites={sitesOf(search)} />
          <span className="subscription-item-title">{search}</span>
        </button>
      }
    />
  );

  return (
    <section className="settings-section">
      <form
        className="flex items-center gap-2 mb-3"
        onSubmit={(event) => {
          event.preventDefault();
          add();
        }}
      >
        <label className="visually-hidden" htmlFor="subscription-new-search">
          New search
        </label>
        <TagSearchInput
          id="subscription-new-search"
          scope="vocabulary"
          placeholder="tags · ~either · -not · score:>5"
          value={newSearch}
          onChange={setNewSearch}
          onClear={() => setNewSearch('')}
          onSubmit={add}
        />
        <button
          className="btn btn-primary btn-sm shrink-0"
          type="submit"
          disabled={!normalizedNew || alreadyFollowed || addTag.isPending}
        >
          {alreadyFollowed ? 'Subscribed' : 'Subscribe'}
        </button>
        <HelpPopover text={HELP} />
      </form>

      <SearchPanel
        title="Filter subscriptions"
        filters={filter.chips}
        search={
          <input
            className="form-control"
            type="search"
            name="subscription-filter"
            autoComplete="off"
            aria-label="Filter subscriptions by name"
            placeholder="Name"
            value={filter.text}
            onChange={(event) => filter.setText(event.target.value)}
          />
        }
      >
        <PanelSection
          label="Sites"
          aside={sites.length > 0 ? `${filter.shownSites} of ${sites.length}` : undefined}
        >
          <div className="panel-pills">
            {sites.map((site) => (
              <PanelToggle
                key={site.id}
                pressed={!filter.hiddenSites.has(site.id)}
                onToggle={() => filter.toggleSite(site.id)}
                icon={<SiteLogo url={site.baseUrl} className="panel-pill-logo" />}
              >
                {site.name}
              </PanelToggle>
            ))}
          </div>
        </PanelSection>
      </SearchPanel>

      {shown.tags.length || shown.artistSearches.length || shown.artists.length || shown.pools.length ? null : (
        <NothingShown
          filtered={Boolean(tags.length || artists.length || pools.length)}
          loading={subscriptions.isLoading}
        />
      )}
      {/* Shown with no searches too: its text view is where a list of searches is pasted. */}
      {subscriptions.isLoading ? null : (
        <ListGroup
          title="Searches"
          count={shown.tags.length}
          rows={PILL_ROWS}
          className="subscription-pills"
          text={
            <ListTextEditor
              id="subscription-tags"
              label="One search per row"
              saveLabel="Save searches"
              saved={tags}
              saving={updateTags.isPending}
              parse={rows}
              onSave={save}
            />
          }
        >
          {shown.tags.map(searchItem)}
        </ListGroup>
      )}
      <ListGroup title="Artists" count={shown.artists.length + shown.artistSearches.length} rows={PILL_ROWS} className="subscription-pills">
        {shown.artistSearches.map(searchItem)}
        {shown.artists.map((artist) => (
          <ListItem
            key={`artist:${artist}`}
            className="subscription-pill"
            removeLabel={`Unfollow ${artist}`}
            removeDisabled={unfollowArtist.isPending}
            onRemove={() => void removeArtist(artist)}
            open={
              <span className="subscription-item-open">
                <SiteLogos sites={sitesOf(artist)} />
                <span className="subscription-item-title">{artist}</span>
              </span>
            }
          />
        ))}
      </ListGroup>
      <ListGroup title="Pools" count={shown.pools.length} rows={COVER_ROWS} className="subscription-covers">
        {shown.pools.map((pool) => (
          <ListItem
            key={`${pool.siteId}:${pool.poolId}`}
            className="subscription-cover-card"
            removeLabel={`Unsubscribe from ${pool.name}`}
            removeDisabled={unfollowPool.isPending}
            onRemove={() => void removePool(pool)}
            open={
              <PoolLink
                pool={pool}
                sites={sites.filter((site) => site.id === pool.siteId)}
                onOpen={() => setPoolOrigin('subscriptions')}
              />
            }
          />
        ))}
      </ListGroup>
    </section>
  );
}

export function SubscriptionsSettings() {
  return (
    <div className="col-12">
      <Subscriptions />
    </div>
  );
}
