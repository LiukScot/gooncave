import { ChevronUp, Heart } from 'lucide-react';

import type { ExplorePost } from '@/api';

/** The favorite heart's tooltip, in a result card and in the open post: what a press does, or why it cannot. */
export const favoriteHint = (siteName: string, allowed: boolean, favorited: boolean): string =>
  !allowed
    ? `Favorites are unavailable for ${siteName}. Check supported features and credentials in Settings → Accounts.`
    : favorited
      ? 'Remove from favorites and delete the saved copy'
      : 'Favorite and save to your library now';

/** The score, or the vote buttons when the site takes votes, and the favorite heart. */
export function ExploreCardActions({
  post,
  canVote,
  favoriteAllowed,
  isFavorited,
  currentVote,
  voteBusy,
  favoriteBusy,
  onVote,
  onFavorite
}: {
  post: ExplorePost;
  canVote: boolean;
  favoriteAllowed: boolean;
  isFavorited: boolean;
  currentVote: 1 | -1 | null;
  voteBusy: boolean;
  favoriteBusy: boolean;
  onVote: (post: ExplorePost, score: 1 | -1) => void;
  onFavorite: (post: ExplorePost) => void;
}) {
  return (
    <span className="explore-card-actions">
      {canVote ? (
        <button
          type="button"
          className={`gallery-chip gallery-vote-button${currentVote === 1 ? ' is-voted' : ''}`}
          data-test-id="explore-upvote"
          aria-label={`${currentVote === 1 ? 'Undo upvote' : 'Upvote'}; score ${post.score ?? 'unavailable'}`}
          aria-pressed={currentVote === 1}
          disabled={voteBusy}
          onClick={() => onVote(post, 1)}
        >
          <ChevronUp className="size-3 gallery-vote-arrow" aria-hidden="true" />
          <span>{post.score ?? '—'}</span>
        </button>
      ) : post.score !== null ? (
        <span className="gallery-chip" data-test-id="explore-score">
          <span className="sr-only">Score </span>
          {post.score}
        </span>
      ) : null}
      <button
        type="button"
        className={`explore-action-btn${isFavorited ? ' is-active' : ''}`}
        aria-label={isFavorited ? 'Unfavorite' : 'Favorite'}
        aria-pressed={isFavorited}
        aria-busy={favoriteBusy}
        disabled={!favoriteAllowed}
        title={favoriteHint(post.siteName, favoriteAllowed, isFavorited)}
        onClick={() => onFavorite(post)}
      >
        <Heart
          className="size-4"
          aria-hidden="true"
          fill={isFavorited ? 'currentColor' : 'none'}
        />
      </button>
    </span>
  );
}
