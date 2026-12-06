import { ExploreDetailPanel } from './ExploreDetailPanel';
import { explorePostKey, type ExploreController } from './useExploreController';

import type { ExplorePost } from '@/api';

/** The open post over the grid, with what its site allows and the controls to move on. */
export function ExploreOpenPost({ ctl, post }: { ctl: ExploreController; post: ExplorePost }) {
  const key = explorePostKey(post);
  const site = ctl.siteById.get(post.siteId);
  const favorited = ctl.isFavorited(post);
  return (
    <ExploreDetailPanel
      post={post}
      prevPost={ctl.prevPost}
      nextPost={ctl.nextPost}
      prevPreview={ctl.prevPreview}
      nextPreview={ctl.nextPreview}
      supportsVote={site?.supportsVote ?? false}
      canVote={site?.canVote ?? false}
      canFavorite={site?.canFavorite ?? false}
      favorited={favorited}
      voted={ctl.voteOf(post)}
      voteBusy={ctl.pendingVoteKeys.has(key)}
      favoriteBusy={ctl.pendingFavoriteKey === key}
      backLabel={ctl.backLabel}
      hasPrev={ctl.hasPrev}
      hasNext={ctl.hasNext}
      waitingNext={ctl.waitingNext}
      onGoRelative={ctl.goRelative}
      onClose={ctl.closeDetail}
      onVote={(score) => void ctl.votePost(post, score)}
      onFavorite={() => void ctl.toggleFavorite(post, favorited)}
      onSelectTag={(tag, category) => void ctl.selectTag(tag, category)}
      onOpenRelated={ctl.openExcursion}
    />
  );
}
