import { describe, expect, it, vi } from 'vitest';

import { syncFavorite, type FavoriteSync } from './favoriteSync';

type Vote = 1 | -1 | null;

/** A site that records each call, with the person's choice and deferred vote as plain fields. */
const site = (overrides: Partial<FavoriteSync> = {}) => {
  const state = { desired: true, deferred: undefined as Vote | undefined };
  const calls: string[] = [];
  const sync: FavoriteSync = {
    favorited: false,
    vote: null,
    autoVote: false,
    desired: () => state.desired,
    deferredVote: () => state.deferred,
    add: vi.fn(async () => {
      calls.push('add');
      return { voteError: null };
    }),
    remove: vi.fn(async () => {
      calls.push('remove');
    }),
    sendVote: vi.fn(async (vote: Vote) => {
      calls.push(`vote ${vote}`);
    }),
    onAbandoned: vi.fn(),
    onAutoVoteFailed: vi.fn(),
    onWritten: vi.fn(),
    onVoteFailed: vi.fn(),
    sleep: async () => {},
    ...overrides
  };
  return { state, calls, sync };
};

describe('syncFavorite', () => {
  it('adds the favorite once', async () => {
    const { calls, sync } = site();
    expect(await syncFavorite(sync)).toEqual({ favorited: true, sent: true });
    expect(calls).toEqual(['add']);
    expect(sync.onWritten).toHaveBeenCalledOnce();
  });

  it('sends nothing when the person changes their mind before it settles', async () => {
    const { state, calls, sync } = site();
    sync.sleep = async () => {
      state.desired = false;
    };
    expect(await syncFavorite(sync)).toEqual({ favorited: false, sent: false });
    expect(calls).toEqual([]);
  });

  it('follows a click made while the add was on its way', async () => {
    const { state, calls, sync } = site();
    sync.add = async () => {
      calls.push('add');
      state.desired = false;
      return { voteError: null };
    };
    expect(await syncFavorite(sync)).toEqual({ favorited: false, sent: true });
    expect(calls).toEqual(['add', 'remove']);
  });

  it('tries again after a favorite taken back while it waited', async () => {
    const { calls, sync } = site();
    let answers = [null, { voteError: null }];
    sync.add = async () => {
      calls.push('add');
      const [next, ...rest] = answers;
      answers = rest;
      return next ?? null;
    };
    expect(await syncFavorite(sync)).toEqual({ favorited: true, sent: true });
    expect(sync.onAbandoned).toHaveBeenCalledOnce();
    expect(calls).toEqual(['add', 'add']);
  });

  it('reports a failed upvote that no later vote replaces', async () => {
    const { sync } = site({ autoVote: true });
    sync.add = async () => ({ voteError: 'votes are closed' });
    await syncFavorite(sync);
    expect(sync.onAutoVoteFailed).toHaveBeenCalledWith('votes are closed');
  });

  it('sends a vote cast meanwhile after the upvote, from what the site has', async () => {
    const { state, calls, sync } = site({ autoVote: true });
    state.deferred = -1;
    await syncFavorite(sync);
    expect(calls).toEqual(['add', 'vote -1']);
    expect(sync.sendVote).toHaveBeenCalledWith(-1, 1);
    expect(sync.onAutoVoteFailed).not.toHaveBeenCalled();
  });

  it('skips a vote cast meanwhile that the site already has', async () => {
    const { state, calls, sync } = site({ autoVote: true });
    state.deferred = 1;
    await syncFavorite(sync);
    expect(calls).toEqual(['add']);
  });

  it('reports a vote cast meanwhile that failed, with the vote the site kept', async () => {
    const { state, sync } = site({ vote: -1 });
    state.deferred = 1;
    const error = new Error('offline');
    sync.sendVote = async () => {
      throw error;
    };
    expect(await syncFavorite(sync)).toEqual({ favorited: true, sent: true });
    expect(sync.onVoteFailed).toHaveBeenCalledWith(1, -1, error);
  });

  it('returns what the site has when a write fails', async () => {
    const error = new Error('offline');
    const { state, sync } = site({ favorited: true });
    state.desired = false;
    sync.remove = async () => {
      throw error;
    };
    expect(await syncFavorite(sync)).toEqual({ favorited: true, sent: false, error });
    expect(sync.onWritten).not.toHaveBeenCalled();
  });
});
