import type { ExploreSort } from '@/api';
import type { ExploreDetailNav } from '@/stores/exploreUiStore';

/**
 * Where back leads from an open Explore post. The close button and the swipe from the left edge
 * both ask this, so the two cannot send the reader to different places.
 *
 * - `pool`: the pool the post was read in, which is not the entry before it.
 * - `excursion`: the screen an excursion (a related post, a post opened over the Gallery) came
 *   from; with `byHistory` that screen is the entry before, so back is one plain history step.
 * - `pushed`: the results, one history entry back.
 * - `grid`: the results, in this same entry, as after a post opened from its link.
 */
export type DetailBack =
  | { to: 'pool' }
  | { to: 'excursion'; byHistory: boolean }
  | { to: 'pushed' }
  | { to: 'grid' };

export const detailBack = ({
  inPool,
  excursion,
  entryPushed
}: {
  inPool: boolean;
  excursion: { returnsByBack?: boolean } | null;
  entryPushed: boolean;
}): DetailBack => {
  if (inPool) return { to: 'pool' };
  if (excursion) return { to: 'excursion', byHistory: excursion.returnsByBack === true };
  return entryPushed ? { to: 'pushed' } : { to: 'grid' };
};

/** The detail view's way back: to the pool it was opened from, or to the page it was opened on. */
export function exploreBackLabel(sort: ExploreSort, inPool: boolean): string {
  if (inPool) return 'Back to pool';
  if (sort === 'subscribed') return 'Back to subscriptions';
  if (sort === 'history') return 'Back to history';
  return 'Back to explore';
}

/**
 * The header's Back and Prev/Next for an open post. An excursion brings its own; otherwise they
 * follow the results, where Next stays on at the last post while Load more can fetch another.
 */
export const detailNavControls = ({
  excursion,
  goRelative,
  anchorIndex,
  count,
  hasMore,
  sort,
  inPool
}: {
  excursion: Pick<ExploreDetailNav, 'goRelative' | 'hasPrev' | 'hasNext' | 'backLabel'> | null;
  goRelative: (delta: number) => void;
  /** The open post's place in the results; -1 when they do not hold it. */
  anchorIndex: number;
  count: number;
  hasMore: boolean;
  sort: ExploreSort;
  inPool: boolean;
}) => ({
  goRelative: excursion?.goRelative ?? goRelative,
  hasPrev: excursion?.hasPrev ?? anchorIndex > 0,
  hasNext: excursion?.hasNext ?? (anchorIndex >= 0 && (anchorIndex < count - 1 || hasMore)),
  backLabel: excursion?.backLabel ?? exploreBackLabel(sort, inPool)
});
