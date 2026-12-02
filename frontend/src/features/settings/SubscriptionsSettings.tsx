import { Link, useNavigate } from '@tanstack/react-router';
import { Pencil, X } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';
import { toast } from 'sonner';

import { useSubscriptionFilter } from './useSubscriptionFilter';

import type { BooruSite, PoolSubscription } from '@/api';
import { FoldedBox } from '@/components/FoldedBox';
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

// Rows shown whole before Show more; one row more is shown whole too.
const PILL_ROWS = 8;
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

/** One followed thing: the part that opens it, then its remove button. */
function SubscriptionItem({
  className,
  open,
  removeLabel,
  removeDisabled,
  onRemove
}: {
  className: string;
  open: ReactNode;
  removeLabel: string;
  removeDisabled: boolean;
  onRemove: () => void;
}) {
  return (
    <div className={`subscription-item ${className}`}>
      {open}
      <button
        type="button"
        className="subscription-item-remove"
        aria-label={removeLabel}
        title={removeLabel}
        disabled={removeDisabled}
        onClick={onRemove}
      >
        <X className="size-4" aria-hidden="true" />
      </button>
    </div>
  );
}

/** Searches, artists or pools: a titled block with how many it shows, folded after `rows` rows. */
function SubscriptionGroup({
  title,
  count,
  rows,
  className,
  children
}: {
  title: string;
  count: number;
  rows: number;
  className: string;
  children: ReactNode;
}) {
  // The remove buttons stay hidden until Edit: one per entry took half of every pill.
  const [editing, setEditing] = useState(false);
  if (count === 0) return null;
  return (
    <section className={`appearance-group subscription-group${editing ? ' is-editing' : ''}`} aria-label={title}>
      <div className="subscription-group-head">
        <h3 className="appearance-group-title">
          {title} · {count}
        </h3>
        {/* The tags' edit button of the detail view. */}
        <button
          type="button"
          className={`file-detail-ghost-button file-detail-edit-tags-button${editing ? ' is-active' : ''}`}
          aria-pressed={editing}
          aria-label={editing ? `Done editing ${title.toLowerCase()}` : `Edit ${title.toLowerCase()}`}
          title={editing ? `Done editing ${title.toLowerCase()}` : `Edit ${title.toLowerCase()}`}
          onClick={() => setEditing((current) => !current)}
        >
          <Pencil aria-hidden="true" />
        </button>
      </div>
      <FoldedBox rows={rows} className="subscription-fold">
        <div className={className}>{children}</div>
      </FoldedBox>
    </section>
  );
}

/** The followed searches as text, one per row. A change saved elsewhere drops the draft. */
function SubscriptionTextEditor({
  savedTags,
  saving,
  onSave
}: {
  savedTags: string;
  saving: boolean;
  onSave: (searches: string[]) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState<string | null>(null);

  useEffect(() => setDraft(null), [savedTags]);

  const value = draft ?? savedTags;
  const dirty = rows(value).join('\n') !== savedTags;

  return (
    <details className="subscription-text-editor">
      <summary className="text-sm font-medium">Edit as text</summary>
      <label
        className="block font-medium mt-3 mb-2"
        htmlFor="subscription-tags"
      >
        One search per row
      </label>
      <textarea
        className="form-control mb-2"
        id="subscription-tags"
        name="subscription-tags"
        rows={7}
        spellCheck={false}
        value={value}
        onChange={(event) => setDraft(event.target.value)}
      />
      <div className="flex items-center gap-3">
        <button
          className="btn btn-primary btn-sm"
          type="button"
          disabled={!dirty || saving}
          onClick={() => void onSave(rows(value))}
        >
          {saving ? 'Saving…' : 'Save searches'}
        </button>
        {dirty ? (
          <span className="text-muted-foreground text-xs">
            Unsaved changes
          </span>
        ) : null}
      </div>
    </details>
  );
}

/** Says what was removed, with an Undo that puts it back; an Undo that fails says why. */
const offerUndo = (message: string, putBack: () => Promise<unknown>) =>
  toast.success(message, {
    action: {
      label: 'Undo',
      onClick: () => void putBack().catch((error: Error) => toast.error(error.message))
    }
  });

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

  const add = async () => {
    if (!normalizedNew || alreadyFollowed) return;
    try {
      await addTag.mutateAsync({ search: normalizedNew });
      setNewSearch('');
    } catch {
      // The mutation error is shown as a toast, and the typed text stays.
    }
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
    <SubscriptionItem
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
          void add();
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
          onSubmit={() => void add()}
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

      {shown.tags.length || shown.artistSearches.length || shown.artists.length || shown.pools.length ? (
          <>
            <SubscriptionGroup title="Searches" count={shown.tags.length} rows={PILL_ROWS} className="subscription-pills">
              {shown.tags.map(searchItem)}
            </SubscriptionGroup>
            <SubscriptionGroup title="Artists" count={shown.artists.length + shown.artistSearches.length} rows={PILL_ROWS} className="subscription-pills">
              {shown.artistSearches.map(searchItem)}
              {shown.artists.map((artist) => (
                <SubscriptionItem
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
            </SubscriptionGroup>
            <SubscriptionGroup title="Pools" count={shown.pools.length} rows={COVER_ROWS} className="subscription-covers">
              {shown.pools.map((pool) => (
                <SubscriptionItem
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
            </SubscriptionGroup>
          </>
      ) : (
        <NothingShown
          filtered={Boolean(tags.length || artists.length || pools.length)}
          loading={subscriptions.isLoading}
        />
      )}

      <SubscriptionTextEditor
        savedTags={tags.join('\n')}
        saving={updateTags.isPending}
        onSave={save}
      />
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
