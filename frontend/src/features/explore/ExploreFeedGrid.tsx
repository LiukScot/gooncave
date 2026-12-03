import React, { useMemo } from 'react';

import { ExploreCard } from './ExploreCard';
import { parentIdsOf, postSourceIcon, type feedDaysOf } from './exploreGrid';
import { explorePostKey } from './navSequence';
import { subscriptionReasons } from './subscriptionFeed';
import type { ExploreController } from './useExploreController';

import type { ExplorePost } from '@/api';
import { SelectionLayer } from '@/features/selection/SelectionLayer';
import type { useGridSelection } from '@/features/selection/useGridSelection';

/**
 * The loaded posts as cards, day by day and column by column. `onOpen`, `onVote` and
 * `onFavorite` must be stable: cards redraw only when what they show changes.
 */
export function ExploreFeedGrid({
  ctl,
  days,
  selection,
  gridRef,
  onOpen,
  onVote,
  onFavorite
}: {
  ctl: ExploreController;
  days: ReturnType<typeof feedDaysOf>;
  selection: ReturnType<typeof useGridSelection>;
  gridRef: React.RefCallback<HTMLDivElement>;
  onOpen: (post: ExplorePost) => void;
  onVote: (post: ExplorePost, score: 1 | -1) => void;
  onFavorite: (post: ExplorePost) => void;
}): React.ReactElement {
  const parentIdsOnScreen = useMemo(() => parentIdsOf(ctl.posts), [ctl.posts]);
  const stackByFirstKey = useMemo(
    () => new Map(ctl.stacks.map((stack) => [explorePostKey(stack[0]), stack])),
    [ctl.stacks]
  );
  const site = (post: ExplorePost) => ctl.siteById.get(post.siteId);

  const renderCard = (post: ExplorePost) => {
    const key = explorePostKey(post);
    return (
      <ExploreCard
        key={key}
        selectKey={key}
        selected={selection.selected.has(key)}
        posts={stackByFirstKey.get(key) ?? [post]}
        hasRelations={(active) => Boolean(active.parentId) || active.hasChildren || parentIdsOnScreen.has(active.remoteId)}
        supportsVote={(active) => site(active)?.canVote ?? false}
        canFavorite={(active) => site(active)?.canFavorite ?? false}
        favorited={ctl.isFavorited}
        voted={ctl.voteOf}
        voteBusy={(active) => ctl.pendingVoteKeys.has(explorePostKey(active))}
        favoriteBusy={(active) => ctl.pendingFavoriteKey === explorePostKey(active)}
        sourceIcon={(active) => postSourceIcon(active, site(active))}
        subscriptionReasons={(active) => ctl.sort === 'subscribed' ? subscriptionReasons(active, ctl.subscribedTags, ctl.subscribedPools, ctl.subscriptionAliases) : null}
        onOpen={onOpen}
        onVote={onVote}
        onFavorite={onFavorite}
      />
    );
  };

  return (
    <div {...selection.gridProps} ref={gridRef}>
      {days.map((day) => (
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
  );
}
