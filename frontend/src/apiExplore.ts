import { API_BASE, apiFetch, handle, jsonHeaders } from './apiHttp';
import {
  type ExploreSort,
  type ExploreWindow,
  type ExploreComment,
  type FileCommentSource,
  type ExplorePost,
  type PoolNavigator,
  type PoolPage,
  type RelatedPost,
  type ExploreSearchResponse,
  type SubscriptionFeedResponse,
  exploreTotalsSchema,
} from './apiSchemas';

const matchPost = (post: ExplorePost) =>
  post.matchPreviewUrl
    ? [{
        key: `${post.siteId}:${post.remoteId}`,
        matchPreviewUrl: post.matchPreviewUrl,
        width: post.width,
        height: post.height,
        fileExt: post.fileExt,
        uploader: post.uploader
      }]
    : [];
/** Explore: posts, subscriptions, History and the post detail. */
export const apiExplore = {
  explorePosts: async (params: {
    tags: string[];
    sort: ExploreSort;
    window: ExploreWindow;
    /** Any date inside the period to show, YYYY-MM-DD. */
    date?: string;
    siteIds?: string[];
    page: number;
    limit?: number;
    signal?: AbortSignal;
  }) => {
    const query = new URLSearchParams({
      tags: params.tags.join(' '),
      sort: params.sort,
      window: params.window,
      page: String(params.page)
    });
    if (params.date) query.set('date', params.date);
    if (params.limit) query.set('limit', String(params.limit));
    if (params.siteIds) query.set('sites', params.siteIds.join(','));
    const res = await apiFetch(
      `${API_BASE}/explore/posts?${query.toString()}`,
      params.signal ? { signal: params.signal } : undefined
    );
    return handle<ExploreSearchResponse>(res);
  },
  exploreTotals: async (params: {
    tags: string[];
    sort: ExploreSort;
    window: ExploreWindow;
    /** Any date inside the period, YYYY-MM-DD. */
    date?: string;
    siteIds: string[];
    signal?: AbortSignal;
  }) => {
    const query = new URLSearchParams({
      tags: params.tags.join(' '),
      sort: params.sort,
      window: params.window,
      sites: params.siteIds.join(',')
    });
    if (params.date) query.set('date', params.date);
    const res = await apiFetch(
      `${API_BASE}/explore/totals?${query.toString()}`,
      params.signal ? { signal: params.signal } : undefined
    );
    return exploreTotalsSchema.parse(await handle<unknown>(res));
  },
  exploreSubscriptions: async (params: {
    siteIds?: string[];
    cursor?: string;
    limit?: number;
    unread?: boolean;
    signal?: AbortSignal;
  }) => {
    const query = new URLSearchParams();
    if (params.limit) query.set('limit', String(params.limit));
    if (params.siteIds) query.set('sites', params.siteIds.join(','));
    if (params.cursor) query.set('cursor', params.cursor);
    if (params.unread) query.set('unread', '1');
    const res = await apiFetch(
      `${API_BASE}/explore/subscriptions?${query.toString()}`,
      params.signal ? { signal: params.signal } : undefined
    );
    return handle<SubscriptionFeedResponse>(res);
  },
  /** Saved subscription posts newer than `after` (a feed's `newestAt`). */
  newSubscriptionPosts: async (params: {
    siteIds: string[];
    after: number;
    unread: boolean;
    signal?: AbortSignal;
  }) => {
    const query = new URLSearchParams({
      sites: params.siteIds.join(','),
      after: String(params.after)
    });
    if (params.unread) query.set('unread', '1');
    const res = await apiFetch(
      `${API_BASE}/explore/subscriptions/new?${query.toString()}`,
      params.signal ? { signal: params.signal } : undefined
    );
    return handle<{ count: number }>(res);
  },
  subscriptionProgress: async () => {
    const res = await apiFetch(`${API_BASE}/explore/subscriptions/progress`);
    return handle<{
      read: number | null;
      total: number | null;
      sites: string[] | null;
      slowSites: string[];
      slowConnection: boolean;
    }>(res);
  },
  readHistory: async (params: {
    siteIds: string[];
    cursor: string | null;
    limit: number;
    /** Tags every entry must have, separated by spaces. */
    tags?: string;
    /** Only entries read at or after this RFC 3339 time. */
    since?: string | null;
    signal?: AbortSignal;
  }) => {
    const query = new URLSearchParams({
      sites: params.siteIds.join(','),
      limit: String(params.limit)
    });
    if (params.cursor) query.set('cursor', params.cursor);
    if (params.tags) query.set('tags', params.tags);
    if (params.since) query.set('since', params.since);
    const res = await apiFetch(
      `${API_BASE}/read-marks/history?${query.toString()}`,
      params.signal ? { signal: params.signal } : undefined
    );
    return handle<{ posts: ExplorePost[]; nextCursor: string | null }>(res);
  },
  /** Drops the read marks behind History entries (`siteId:remoteId`), so they count as unread again. */
  removeHistory: async (entries: string[]) => {
    const res = await apiFetch(`${API_BASE}/read-marks/history/remove`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ entries })
    });
    return handle<{ removed: number }>(res);
  },
  exploreGalleryMatches: async (
    posts: ExplorePost[],
    signal?: AbortSignal
  ) => {
    const res = await apiFetch(`${API_BASE}/explore/gallery-matches`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ posts: posts.flatMap(matchPost) }),
      signal
    });
    return handle<{ keys: string[] }>(res);
  },
  /** Pairs of keys: a post of `posts`, then the post of `earlier` or `posts` it is a copy of. */
  exploreCopies: async (
    posts: ExplorePost[],
    earlier: ExplorePost[],
    signal?: AbortSignal
  ) => {
    const res = await apiFetch(`${API_BASE}/explore/copies`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({
        posts: posts.flatMap(matchPost),
        earlier: earlier.flatMap(matchPost)
      }),
      signal
    });
    return handle<{ copies: [string, string][] }>(res);
  },
  exploreVote: async (payload: {
    siteId: string;
    remoteId: string;
    score: 1 | 0 | -1;
    previousScore?: 1 | -1;
  }) => {
    const res = await apiFetch(`${API_BASE}/explore/vote`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    return handle<{ ok: boolean }>(res);
  },
  exploreFavorite: async (payload: {
    siteId: string;
    remoteId: string;
    fileUrl?: string;
    autoVote?: boolean;
  }) => {
    const res = await apiFetch(`${API_BASE}/explore/favorite`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    return handle<{ ok: boolean; fileId: string | null; voteError: string | null }>(res);
  },
  /** Title and description of one explore post, on boorus that have them. */
  explorePostText: async (siteId: string, remoteId: string) => {
    const params = new URLSearchParams({ siteId, remoteId });
    const res = await apiFetch(
      `${API_BASE}/explore/post-text?${params.toString()}`
    );
    return handle<{ title: string | null; description: string | null }>(res);
  },
  /**
   * The comments on one post, oldest first, with their text as the Markdown
   * subset. `supported` is false for sites that publish no comments.
   */
  explorePostComments: async (siteId: string, remoteId: string) => {
    const params = new URLSearchParams({ siteId, remoteId });
    const res = await apiFetch(
      `${API_BASE}/explore/post-comments?${params.toString()}`
    );
    return handle<{ supported: boolean; comments: ExploreComment[] }>(res);
  },
  /** The same, for every post a library file was saved from that has comments. */
  fileComments: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/comments`);
    return handle<{ supported: boolean; sources: FileCommentSource[] }>(res);
  },
  /**
   * The tags of one post, with the category the booru filed each under.
   * Search results do not always carry them: gelbooru-style listings report
   * no category at all, so everything arrives as 'general' (issue #311).
   */
  exploreDetailTags: async (
    siteId: string,
    remoteId: string,
    signal?: AbortSignal
  ) => {
    const params = new URLSearchParams({ siteId, remoteId });
    const res = await apiFetch(
      `${API_BASE}/explore/post-tags?${params.toString()}`,
      signal ? { signal } : undefined
    );
    return handle<{
      tags: ExplorePost['tags'];
      fileUrl: string | null;
    }>(res);
  },
  /**
   * The parent and child posts of one post. The caller passes what the
   * search already told it, so a post standing alone never reaches a booru.
   */
  exploreRelations: async (
    post: Pick<ExplorePost, 'siteId' | 'remoteId' | 'parentId' | 'hasChildren'>,
    signal?: AbortSignal
  ) => {
    const params = new URLSearchParams({
      siteId: post.siteId,
      remoteId: post.remoteId,
      hasChildren: post.hasChildren ? 'true' : 'false'
    });
    if (post.parentId) params.set('parentId', post.parentId);
    const res = await apiFetch(
      `${API_BASE}/explore/post-relations?${params.toString()}`,
      signal ? { signal } : undefined
    );
    return handle<{ posts: RelatedPost[] }>(res);
  },
  /** The pools one explore post belongs to, with its neighbouring pages. */
  explorePostPools: async (
    post: Pick<ExplorePost, 'siteId' | 'remoteId' | 'poolIds'>,
    signal?: AbortSignal
  ) => {
    const params = new URLSearchParams({
      siteId: post.siteId,
      remoteId: post.remoteId
    });
    // Sent only when the booru actually answered: the parameter's absence is
    // what tells the server to go and look, and an empty one means "none".
    if (post.poolIds !== null) params.set('poolIds', post.poolIds.join(','));
    const res = await apiFetch(
      `${API_BASE}/explore/post-pools?${params.toString()}`,
      signal ? { signal } : undefined
    );
    return handle<{ pools: PoolNavigator[] }>(res);
  },
  /** The same, for a file already in the library. */
  filePools: async (fileId: string, signal?: AbortSignal) => {
    const res = await apiFetch(
      `${API_BASE}/files/${fileId}/pools`,
      signal ? { signal } : undefined
    );
    return handle<{ pools: PoolNavigator[] }>(res);
  },
  /** One post by id, for a caller holding nothing but the id. */
  explorePost: async (
    siteId: string,
    remoteId: string,
    signal?: AbortSignal
  ) => {
    const params = new URLSearchParams({ siteId, remoteId });
    const res = await apiFetch(
      `${API_BASE}/explore/post?${params.toString()}`,
      signal ? { signal } : undefined
    );
    return handle<{ post: ExplorePost }>(res);
  },
  /** One page of a pool, in reading order. */
  poolPage: async (
    siteId: string,
    poolId: string,
    page: number,
    signal?: AbortSignal
  ) => {
    const params = new URLSearchParams({
      siteId,
      poolId,
      page: String(page)
    });
    const res = await apiFetch(
      `${API_BASE}/explore/pool?${params.toString()}`,
      signal ? { signal } : undefined
    );
    return handle<PoolPage>(res);
  },
  /** The same group, for a file already in the library. */
  fileRelations: async (fileId: string, signal?: AbortSignal) => {
    const res = await apiFetch(
      `${API_BASE}/files/${fileId}/relations`,
      signal ? { signal } : undefined
    );
    return handle<{ posts: RelatedPost[] }>(res);
  },
  exploreUnfavorite: async (payload: { siteId: string; remoteId: string }) => {
    const res = await apiFetch(`${API_BASE}/explore/unfavorite`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    return handle<{ ok: boolean; removedLocalFile: boolean }>(res);
  }
};
