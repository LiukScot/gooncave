type Vote = 1 | -1 | null;

/** Clicks closer together than this are sent as one change. */
const FAVORITE_SETTLE_MS = 150;

const settle = () => new Promise<void>((resolve) => globalThis.setTimeout(resolve, FAVORITE_SETTLE_MS));

export type FavoriteSync = {
  /** What the site has when the sync starts. */
  favorited: boolean;
  /** The vote the site has when the sync starts. */
  vote: Vote;
  /** Whether adding the favorite also casts an upvote on the site. */
  autoVote: boolean;
  /** The person's latest choice, read again after every response. */
  desired: () => boolean;
  /** A vote cast while the favorite was being written, sent once it is. */
  deferredVote: () => Vote | undefined;
  /** Adds the favorite; `null` when the person took it back while it waited. */
  add: () => Promise<{ voteError: string | null } | null>;
  remove: () => Promise<unknown>;
  sendVote: (vote: Vote, previous: Vote) => Promise<unknown>;
  /** Taken back while it waited: nothing was added. */
  onAbandoned: () => void;
  /** The favorite went through and its upvote did not, with no later vote to replace it. */
  onAutoVoteFailed: (error: string) => void;
  /** Either change reached the site. */
  onWritten: () => void;
  /** The deferred vote failed; the site keeps `remote`. */
  onVoteFailed: (vote: Vote, remote: Vote, error: unknown) => void;
  sleep?: () => Promise<void>;
};

/**
 * Brings one post's favorite on the site to the person's latest choice, then
 * sends a vote cast meanwhile. Any number of rapid clicks collapses into at
 * most the calls needed to reach the final choice.
 *
 * @returns what the site has at the end, whether an add was sent, and the
 * error that stopped it, if any
 */
export async function syncFavorite(sync: FavoriteSync): Promise<{
  favorited: boolean;
  sent: boolean;
  error?: unknown;
}> {
  const sleep = sync.sleep ?? settle;
  let favorited = sync.favorited;
  let sent = false;
  let remoteVote = sync.vote;

  /** Sends one change; false when an add was taken back while it waited. */
  const write = async (target: boolean) => {
    if (!target) {
      await sync.remove();
      favorited = false;
      return true;
    }
    sent = true;
    const result = await sync.add();
    if (!result) {
      sync.onAbandoned();
      return false;
    }
    favorited = true;
    if (!sync.autoVote) return true;
    remoteVote = result.voteError ? sync.vote : 1;
    if (result.voteError && sync.deferredVote() === undefined) sync.onAutoVoteFailed(result.voteError);
    return true;
  };

  try {
    while (true) {
      if (favorited !== sync.desired()) {
        await sleep();
        const target = sync.desired();
        if (favorited !== target && (await write(target))) sync.onWritten();
        continue;
      }

      const vote = sync.deferredVote();
      if (vote === undefined || vote === remoteVote) break;
      try {
        await sync.sendVote(vote, remoteVote);
        remoteVote = vote;
      } catch (error) {
        sync.onVoteFailed(vote, remoteVote, error);
        break;
      }
    }
  } catch (error) {
    return { favorited, sent, error };
  }
  return { favorited, sent };
}
