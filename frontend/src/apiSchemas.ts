import { z } from 'zod';

export const syncSettingsSchema = z.object({
  url: z.string().nullable(),
  username: z.string().nullable(),
  hasPassword: z.boolean(),
  googleAccount: z.string().nullable(),
  googleAvailable: z.boolean(),
  onlyInFolder: z.number().int().nonnegative()
});
export const googleSignInSchema = z.object({ waiting: z.boolean(), error: z.string().nullable() });
export const googlePageSchema = z.object({ open: z.string().nullable() });
export type SyncSettings = z.infer<typeof syncSettingsSchema>;
export const syncStatusSchema = z.object({
  state: z.enum(['off', 'idle', 'syncing', 'error']),
  lastSyncAt: z.string().nullable(),
  error: z.string().nullable()
});
export type SyncStatus = z.infer<typeof syncStatusSchema>;
export const originalsSchema = z.object({
  upload: z.boolean(),
  keepAll: z.boolean(),
  defaultKeepAll: z.boolean(),
  folderConnected: z.boolean(),
  localBytes: z.number().nonnegative(),
  status: z.object({
    state: z.enum(['idle', 'uploading', 'downloading', 'error']).optional(),
    done: z.number().int().nonnegative().optional(),
    total: z.number().int().nonnegative().optional(),
    error: z.string().nullable().optional()
  })
});
export type Originals = z.infer<typeof originalsSchema>;
export const sizeSchema = z.object({ files: z.number().int().nonnegative(), bytes: z.number().nonnegative() });
export const keepPreviewSchema = z.object({ download: sizeSchema, free: sizeSchema, staying: sizeSchema });
export type KeepPreview = z.infer<typeof keepPreviewSchema>;
export const trashSettingsSchema = z.object({ enabled: z.boolean(), days: z.number().int().positive() });
export const trashSchema = z.object({
  files: z.array(z.object({
    sha256: z.string().min(1),
    path: z.string(),
    thumbUrl: z.string().nullable(),
    purgeAt: z.string().datetime()
  })),
  days: z.number().int().positive()
});
export type TrashSettings = z.infer<typeof trashSettingsSchema>;
export const uploadResultSchema = z.object({
  uploaded: z.array(z.object({ name: z.string(), fileId: z.string() })),
  rejected: z.array(z.object({ name: z.string(), reason: z.string() }))
});

export type UploadResult = z.infer<typeof uploadResultSchema>;
export const photoAddResultSchema = uploadResultSchema.extend({
  deleted: z.number().int().nonnegative(),
  deleteError: z.string().optional()
});
export const sharedSchema = z.object({ shared: z.boolean() });

export const importResultSchema = z.object({
  applied: z.number().int().nonnegative(),
  waiting: z.number().int().nonnegative()
});
export type ImportResult = z.infer<typeof importResultSchema>;
export const libraryProgressSchema = z.object({
  scanning: z.boolean(),
  files: z.number().int().nonnegative(),
  found: z.number().int().nonnegative(),
  waiting: z.number().int().nonnegative(),
  waitingFor: z.object({
    missingFiles: z.number().int().nonnegative(),
    missingSites: z.number().int().nonnegative(),
    other: z.number().int().nonnegative()
  })
});

export const taggingStatusSchema = z.object({
  available: z.boolean(), enabled: z.boolean(), model: z.string().max(200),
  modelBytes: z.number().int().positive(), downloadedBytes: z.number().int().nonnegative(),
  total: z.number().int().nonnegative(), completed: z.number().int().nonnegative(),
  failed: z.number().int().nonnegative(), error: z.string().nullable(),
  state: z.enum(['idle', 'starting', 'downloading', 'loading', 'tagging', 'ready', 'failed'])
});

const qualityCopySchema = z.object({
  width: z.number().int().nonnegative(), height: z.number().int().nonnegative(),
  bytes: z.number().int().nonnegative(), extension: z.string().max(20)
}).nullable();

export const bestQualityStatusSchema = z.object({
  enabled: z.boolean(),
  state: z.enum(['idle', 'waiting', 'checking']),
  nextRoundAt: z.number().int().nullable(),
  waitingForWifi: z.boolean(),
  pictures: z.number().int().nonnegative(),
  compared: z.number().int().nonnegative(),
  outcomes: z.object({
    replaced: z.number().int().nonnegative(), 'not-better': z.number().int().nonnegative(),
    'other-picture': z.number().int().nonnegative(), unavailable: z.number().int().nonnegative(),
    queued: z.number().int().nonnegative(), failed: z.number().int().nonnegative(),
    'no-size': z.number().int().nonnegative(), 'other-format': z.number().int().nonnegative(),
    'other-length': z.number().int().nonnegative(), 'other-sound': z.number().int().nonnegative()
  }),
  recent: z.array(z.object({
    replacedAt: z.string(), provider: z.string().nullable(), fileId: z.string().nullable(),
    before: qualityCopySchema, after: qualityCopySchema
  })).max(10)
});
export type BestQualityStatus = z.infer<typeof bestQualityStatusSchema>;

export const deviceProfileSchema = z.object({
  id: z.string().min(1),
  username: z.string(),
  libraryRoot: z.string(),
  createdAt: z.string(),
  updatedAt: z.string(),
  lastLoginAt: z.null(),
  capabilities: z.object({
    library: z.boolean(),
    boorus: z.boolean(),
    favorites: z.boolean().optional(),
    favoritesAutoSync: z.boolean().optional(),
    subscriptions: z.boolean().optional(),
    sourceMatching: z.boolean().optional(),
    tagging: z.boolean().optional(),
    duplicates: z.boolean().optional(),
    autoFavorite: z.boolean().optional(),
    tagRefresh: z.boolean().optional(),
    sync: z.boolean().optional(),
    browserSignIn: z.boolean().optional(),
    openFolder: z.boolean().optional(),
    photoLibrary: z.boolean().optional(),
    shareSheet: z.boolean().optional()
  })
});
export type DeviceProfile = z.infer<typeof deviceProfileSchema>;

export type Folder = {
  id: string;
  path: string;
  createdAt: string;
  updatedAt: string;
  lastScanAt: string | null;
};

export type FileItem = {
  id: string;
  folderId: string;
  path: string;
  /** REMOTE: shown from synced metadata; the original is not on this device yet. */
  locationType: 'LOCAL' | 'REMOTE';
  sizeBytes: number;
  mtime: string;
  sha256: string;
  phash: string | null;
  mediaType: 'IMAGE' | 'VIDEO';
  width: number | null;
  height: number | null;
  durationMs: number | null;
  thumbPath: string | null;
  thumbUrl: string | null;
  /** Why a file missing here still has no preview, e.g. its site is not answering. */
  previewProblem?: string | null;
  /** This device cannot read a frame of this format, so it makes no preview or tags from it. */
  unreadable?: boolean;
  providerGif?: boolean;
  stars: number;
  /** ISO timestamp of the next allowed vote, null when never voted. */
  nextStarAt: string | null;
  providers?: Partial<Record<'SAUCENAO' | 'FLUFFLE', ProviderRun>>;
  favoriteProviders?: string[];
  /** The booru post this file came from has a parent or children. */
  hasRelations?: boolean;
  createdAt: string;
  updatedAt: string;
};

export type DoubleTapAction = 'zoom' | 'exit';

export type ExtraSettings = {
  gamesTabEnabled: boolean;
  starsEnabled: boolean;
  autoVoteOnFavorite: boolean;
  /** Marks Explore posts read and offers "Unread only" there. */
  readTrackingEnabled: boolean;
  exploreStackDuplicates: boolean;
  /** iPhone: delete the originals from Photos once they are in the library. */
  deleteAddedPhotos: boolean;
  /** What a double tap in fullscreen does: zoom in and back out, or leave fullscreen. */
  doubleTap: DoubleTapAction;
  /** Dragging the picture down from the top of the page enters fullscreen; up or down leaves it. */
  pullFullscreen: boolean;
  /** Fullscreen also shows the More actions button, with every action in its menu. */
  fullscreenActions: boolean;
  /** Replaces a library picture with a better copy of it found on a site. */
  keepBestQuality: boolean;
  /** Shows counts and errors of background work in Extra: tagging, best quality, cache space. */
  debugInfo: boolean;
  maxGridColumns: number;
  /** How far a double tap on either side of a video jumps: 5, 10, 15 or 30. */
  videoSkipSeconds: number;
  /** The most the cache of loaded posts and pictures may hold, in GB; 0 keeps everything. */
  cacheLimitGb: CacheLimitGb;
};

/** The sizes the cache can be limited to, in GB, smallest first; 0 means no limit. */
export const CACHE_LIMITS_GB = [1, 3, 5, 10, 0] as const;
export type CacheLimitGb = (typeof CACHE_LIMITS_GB)[number];

/**
 * Mirrors the backend defaults, used while the real settings are still in
 * flight so nothing flickers out of the UI on first paint.
 */
export const EXTRA_SETTINGS_DEFAULTS: ExtraSettings = {
  gamesTabEnabled: true,
  starsEnabled: false,
  autoVoteOnFavorite: true,
  readTrackingEnabled: true,
  exploreStackDuplicates: false,
  deleteAddedPhotos: false,
  doubleTap: 'zoom',
  pullFullscreen: true,
  fullscreenActions: true,
  keepBestQuality: false,
  debugInfo: false,
  maxGridColumns: 0,
  videoSkipSeconds: 10,
  cacheLimitGb: 3
};

export type BlacklistSettings = {
  /** Normalised tags; a file or post carrying any of them is hidden. */
  tags: string[];
  applyToExplore: boolean;
  applyToGallery: boolean;
  applyToSubscriptions: boolean;
};

/** Mirrors the backend defaults, used while the real settings load. */
export const BLACKLIST_DEFAULTS: BlacklistSettings = {
  tags: [],
  applyToExplore: true,
  applyToGallery: false,
  applyToSubscriptions: false
};

/** The saved searches and followed artists, as stored. */
export type SubscriptionTargets = {
  tags: string[];
  artists: string[];
  /** Searches the tag vocabulary renamed, with the tag their posts now carry instead. */
  aliases?: Record<string, string>;
};

/** A FurAffinity account whose watchlist could not be synced with the artists. */
export type ArtistSyncError = {
  siteId: string;
  siteName: string;
  error: string;
};

export type SubscriptionSettings = {
  tags: string[];
  artists: string[];
  /** The searches that name one artist; still searches, not followed on FurAffinity. */
  artistSearches?: string[];
  /** For each search and artist, the ids of the enabled sites where it has results. */
  siteHits: Record<string, string[]>;
  artistErrors: ArtistSyncError[];
  targets: Array<{ kind: 'tag' | 'artist'; value: string }>;
};

/** A followed pool, with what the subscriptions list shows of it. */
export type PoolSubscription = {
  siteId: string;
  siteName: string;
  poolId: string;
  name: string;
  postCount: number;
  coverUrl: string | null;
};

export type DuplicateFile = {
  id: string;
  folderId: string;
  path: string;
  mtime?: string;
  mediaType: 'IMAGE' | 'VIDEO';
  sizeBytes: number;
  width: number | null;
  height: number | null;
  durationMs: number | null;
  thumbUrl: string | null;
  favoriteProviders?: string[];
  providers?: Partial<Record<'SAUCENAO' | 'FLUFFLE', ProviderRun>>;
};

export type DuplicateGroup = {
  key: string;
  files: DuplicateFile[];
};

export type DuplicateScanStats = {
  totalFiles: number;
  eligibleFiles: number;
  comparedFiles: number;
  comparisons: number;
  skippedNoSignature: number;
  pixelThreshold: number;
};

export type DuplicateScanResult = {
  groups: DuplicateGroup[];
  stats: DuplicateScanStats;
};

export type DuplicateScanProgress = {
  phase: 'preparing' | 'exact-hash' | 'phash' | 'signature' | 'done';
  processed: number;
  total: number;
  comparisons: number;
  groups: number;
  skippedNoSignature: number;
  message: string;
};

export type DuplicateScanStatus = {
  status: 'idle' | 'running' | 'done' | 'error';
  startedAt: string | null;
  updatedAt: string;
  progress: DuplicateScanProgress | null;
  result: DuplicateScanResult | null;
  error: string | null;
  /** Set on a finished scan: the library changed after it started. */
  stale?: boolean;
};

export type DuplicateSettings = {
  enabled: boolean;
  style: 'favorite_all' | 'preferred_only' | null;
  preferredProviders: string[];
};

export type DuplicatePolicyAction = {
  id: string;
  groupKey: string;
  kind: 'add_favorite' | 'confirm_favorite' | 'remove_favorite' | 'reuse_file' | 'delete_file' | 'attention';
  status: 'planned' | 'completed' | 'failed' | 'skipped';
  provider: string | null;
  remoteId: string | null;
  fileId: string | null;
  fileName: string | null;
  message: string;
};

export type DuplicatePolicyRun = {
  id: string;
  kind: 'preview' | 'apply';
  status: 'planning' | 'ready' | 'running' | 'completed' | 'partial' | 'failed';
  style: Exclude<DuplicateSettings['style'], null>;
  preferredProviders: string[];
  reason: string;
  totalGroups: number;
  processedGroups: number;
  counts: {
    added: number;
    removed: number;
    reused: number;
    deleted: number;
    needsAttention: number;
  };
  error: string | null;
  createdAt: string;
  updatedAt: string;
  completedAt: string | null;
  actions: DuplicatePolicyAction[];
};

export type DuplicateScanOptions = {
  intent?: 'automatic' | 'manual';
  mediaType?: 'IMAGE' | 'VIDEO' | 'ALL';
  pixelThreshold?: number;
  sampleSize?: number;
  videoFrames?: number;
  maxComparisons?: number;
};

export type SourceEntry = {
  key: string;
  label: string;
  count: number;
};

export type SourceSettings = {
  display: string[];
  targets: string[];
  displayInitialized?: boolean;
};

/** `failed`: files whose first week of searches found no source, which Search again queues. */
export type SourceProgress = {
  total: number;
  matched: number;
  failed: number;
  pending: number;
  queued: number;
};

export type CredentialProvider = 'E621' | 'DANBOORU' | 'SAUCENAO';

export type CredentialSummary = {
  provider: CredentialProvider;
  username: string | null;
  hasApiKey: boolean;
  source: 'db' | 'env' | 'none';
  updatedAt: string | null;
};

// Tag source is an opaque string: it can be a legacy preset key ('E621',
// 'DANBOORU', 'GELBOORU', 'YANDERE', 'KONACHAN', 'SANKAKU', 'IDOL_COMPLEX'),
// the special values 'WD14' or 'MANUAL', or a user_booru_sites.id UUID for a
// fully custom user-added site.
export type FileTag = {
  tag: string;
  /** The tag this one collapses to once aliases are applied. */
  canonicalTag: string;
  category: string;
  source: string;
  score: number | null;
  sourceUrl: string | null;
};

export type BooruEngineType =
  | 'danbooru'
  | 'e621'
  | 'moebooru'
  | 'gelbooru'
  | 'sankaku'
  | 'philomena'
  | 'shimmie'
  | 'szurubooru'
  | 'furaffinity';

export type BooruCredentialSchema =
  | 'username+apikey'
  | 'userid+apikey'
  | 'username+session-cookie'
  | 'apikey-only'
  | 'token'
  | 'none';

export type BooruEngineCapabilities = {
  favorites: boolean;
  tags: boolean;
  sourceMatch: boolean;
  search: boolean;
  vote: boolean;
};

/** Progress of a re-read of one site's tags. One job per account. */
export type TagRefreshProgress = {
  status: 'idle' | 'running' | 'done' | 'error';
  siteId: string | null;
  processed: number;
  total: number;
  updated: number;
  unchanged: number;
  failed: number;
  startedAt: string | null;
  updatedAt: string;
  error: string | null;
};

export type BooruSite = {
  id: string;
  name: string;
  engine: BooruEngineType;
  baseUrl: string;
  username: string | null;
  hasApiKey: boolean;
  hasSessionCookie: boolean;
  isPreset: boolean;
  presetKey: string | null;
  enabled: boolean;
  siteAutoSyncMidnight: boolean;
  siteReverseSyncEnabled: boolean;
  siteAutoFavEnabled: boolean;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
  engineCredentialSchema: BooruCredentialSchema;
  engineSupportsSessionCookie: boolean;
  /** Name of the site GoonCave's browser signs in to, like "Rule34"; null elsewhere. */
  browserSignIn: string | null;
  /** What the site last answered, kept by the core; a credential known to be missing wins. */
  access: SiteAccess;
};

/** `missing`: a credential is not saved; `refused`: the site said no. */
export type SiteAccessState = {
  state: 'ok' | 'missing' | 'refused' | 'unchecked';
  message: string | null;
};

/** Read posts, change favorites and the saved sign-in; null where the site has no such thing. */
export type SiteAccess = {
  read: SiteAccessState;
  favorites: SiteAccessState | null;
  login: SiteAccessState | null;
};

export type BooruDetectionAttemptStatus =
  'matched' | 'no-match' | 'http-error' | 'network-error' | 'timeout';

export type BooruDetectionAttempt = {
  engine: BooruEngineType;
  status: BooruDetectionAttemptStatus;
  httpStatus?: number;
  error?: string;
};

export type BooruDetectionSample = {
  postId: string;
  thumbUrl: string | null;
  postUrl: string;
};

export type BooruDetectionResult =
  | {
      engine: BooruEngineType;
      confidence: 'hostname' | 'probe';
      credentialSchema: BooruCredentialSchema;
      defaultCapabilities: BooruEngineCapabilities | null;
      supportsSessionCookie: boolean;
      sample: BooruDetectionSample | null;
      attempts: BooruDetectionAttempt[];
    }
  | {
      error: 'unknown';
      tried: BooruEngineType[];
      attempts: BooruDetectionAttempt[];
    }
  | {
      error: 'unreachable';
      message: string;
      attempts: BooruDetectionAttempt[];
    };

export type BooruEngineCatalog = {
  engines: Array<{
    type: BooruEngineType;
    credentialSchema: BooruCredentialSchema;
    defaultCapabilities: BooruEngineCapabilities;
    supportedExploreSorts: Array<'new' | 'hot' | 'popular'>;
    supportsExploreTagSearch: boolean;
    supportsSessionCookie: boolean;
    supportsRelations: boolean;
    supportsPools: boolean;
  }>;
  presets: Array<{
    key: string;
    name: string;
    engine: BooruEngineType;
    baseUrl: string;
  }>;
};

export type FoldersResponse = { folders: Folder[] };
export type FilesResponse = { files: FileItem[]; total?: number };
export type SourceResponse = {
  sources: SourceEntry[];
  settings: SourceSettings;
  progress: SourceProgress;
};
export type TagsResponse = {
  tags: FileTag[];
  /** Tags the stored ones imply, derived server-side and never stored. */
  implied: string[];
  favoriteSources?: string[];
  favoriteSourceLinks?: FavoriteSourceLink[];
};

/** What the booru said about the post a library file came from. Each fact is missing when the site gave none. */
export type FileSiteInfo = {
  engine: BooruEngineType;
  uploader?: string;
  postedAt?: string;
  rating?: string;
  score?: number;
  favorites?: number;
};

export type FileSourceText = {
  siteName: string;
  sourceUrl: string;
  title: string | null;
  description: string | null;
};

export type FavoriteSourceLink = {
  siteName: string;
  sourceUrl: string;
};

export type FileTagRefreshStatus = 'queued' | 'running' | 'done' | 'error';

export type FileTagRefreshJob = {
  id: string;
  fileId: string;
  status: FileTagRefreshStatus;
  error: string | null;
};

export type FileTagRefreshResponse = { job: FileTagRefreshJob };

export const FILE_TAG_REFRESH_POLL_MS = 500;

export type TagSuggestion = { tag: string; files: number };

export type ShortcutsResponse = { bindings: Record<string, string> };


/** `history` is the posts already read, newest first; it is not a site's sort. */
export type ExploreSort = 'new' | 'hot' | 'popular' | 'subscribed' | 'history';
/** The sorts that are pages of the menu rather than orders of a search. */
export type ExploreFeed = Extract<ExploreSort, 'subscribed' | 'history'>;
export type ExploreWindow = 'day' | 'week' | 'month' | 'year' | 'all';

export type ExploreComment = {
  id: string;
  author: string;
  body: string;
  score: number | null;
  createdAt: string | null;
};

/** The comments of one post a library file was saved from. */
export type FileCommentSource = {
  siteName: string;
  sourceUrl: string;
  comments: ExploreComment[];
};

/** `siteId` of a History entry that is a Gallery file, whose `remoteId` is the file's id. */
export const LIBRARY_SITE_ID = 'library';

export type ExplorePost = {
  /** The copy of this post in the library, when there is one. */
  libraryFileId?: string | null;
  /** History only: where the original of the library copy is. */
  libraryLocation?: 'LOCAL' | 'REMOTE';
  /** History only: the library copy's own thumbnail, which needs no connection. */
  libraryThumbUrl?: string | null;
  motionThumbnailUrl?: string | null;
  remoteId: string;
  previewUrl: string | null;
  sampleUrl: string | null;
  fileUrl: string | null;
  width: number | null;
  height: number | null;
  score: number | null;
  rating: string | null;
  md5: string | null;
  sourceUrls?: string[];
  matchPreviewUrl?: string | null;
  /** Keys of the loaded posts that show this post's picture, as the core found them. */
  sameLookAs?: string[];
  /** Matches an image already saved as a favorite in the local Gallery. */
  galleryFavoriteMatch?: boolean;
  /** The person unfavorited it, so nothing favorites it again on its own. */
  favoriteDeclined?: boolean;
  createdAt: string | null;
  tags: { tag: string; category: string }[];
  /** The post's title, on the sites that have one and only when the answer brought it. */
  title?: string | null;
  /** The uploader's text, on sites whose search answer has it. Absent: ask for it. */
  description?: string | null;
  /** On sites whose search answer has it. Absent: only asking tells. */
  commentCount?: number | null;
  favCount: number | null;
  uploader: string | null;
  fileExt: string | null;
  fileSize: number | null;
  /** Already in the user's favorites, per the booru or the local library. */
  favorited: boolean;
  /**
   * Already shown to this user, so the Unread only filter can drop it. Absent
   * on posts reached through a pool or relation panel, which list everything.
   */
  read?: boolean;
  /** The vote already cast on the booru: 1, -1, 0 for none, null if unknown. */
  voted: 1 | -1 | 0 | null;
  siteId: string;
  siteName: string;
  engine: BooruEngineType;
  sourceUrl: string;
  /** Post this one is a variant of, null when it is not a child. */
  parentId: string | null;
  /** Whether other posts on the booru name this one as their parent. */
  hasChildren: boolean;
  /**
   * Pools this post is a page of. `null` means the booru's listing does not
   * say — the server has to ask — and `[]` means it said "none".
   */
  poolIds: string[] | null;
};

/** One pool the open post is a page of, with the pages either side of it. */
export type PoolNavigator = {
  poolId: string;
  siteId: string;
  siteName: string;
  name: string;
  /** 1-based page number of the open post. */
  position: number;
  postCount: number;
  /** Ids: the page itself is read when the reader asks for it. */
  prevId: string | null;
  nextId: string | null;
};

export type PoolPagePost = ExplorePost & { position: number };

export type PoolPage = {
  poolId: string;
  siteId: string;
  siteName: string;
  name: string;
  postCount: number;
  page: number;
  pageSize: number;
  posts: PoolPagePost[];
  /** The whole pool's order, so the detail can step past this page. */
  postIds: string[];
};

/**
 * One post of a parent/child group. A whole post, because clicking one opens
 * it inside GoonCave rather than on the booru.
 */
export type RelatedPost = ExplorePost & {
  isParent: boolean;
  isCurrent: boolean;
};

/** One site failing must not blank the page, so failures travel beside results. */
export type ExploreSiteError = {
  siteId: string;
  siteName: string;
  error: string;
  /** `SITE_OFFLINE` when the site is down rather than refusing the account. */
  code?: string | null;
};

/** How many posts a search finds on each site it runs on; null where the site gives no total. */
export const exploreTotalsSchema = z.object({
  totals: z.record(z.string(), z.number().int().nonnegative().nullable())
});

export type ExploreSearchResponse = {
  posts: ExplorePost[];
  siteErrors: ExploreSiteError[];
  sites: string[];
};

export type SubscriptionFeedResponse = {
  posts: ExplorePost[];
  hasMore: boolean;
  nextCursor: string | null;
  /** Sort date of the first post, seconds since 1970; set on the first page. */
  newestAt: number | null;
  /** Sites that could not be read; they leave the feed until it is reloaded. */
  siteErrors: ExploreSiteError[];
};
export type ProviderRun = {
  id: string;
  fileId: string;
  provider: 'SAUCENAO' | 'FLUFFLE';
  status: 'PENDING' | 'RUNNING' | 'COMPLETED' | 'FAILED';
  cachedHit: boolean;
  score: number | null;
  sourceUrl: string | null;
  thumbUrl: string | null;
  results?: {
    sourceUrl: string | null;
    score: number | null;
    distance?: number | null;
    sourceName: string | null;
    thumbUrl: string | null;
  }[];
  createdAt: string;
  completedAt: string | null;
  error: string | null;
};

export type ProvidersResponse = { providers: ProviderRun[]; nextSearch: unknown };
/**
 * What automatic search does next with a file: nothing with no Target (`off`), with the original
 * on another device (`away`) or once a Target is found. `ahead` is the files searched before a
 * queued one, sent only when asked for.
 */
export const nextSearchSchema = z.discriminatedUnion('state', [
  z.object({ state: z.literal('scheduled'), at: z.iso.datetime(), ahead: z.number().int().nonnegative().optional() }),
  z.object({ state: z.enum(['running', 'off', 'found', 'away']) })
]);
export type NextSearch = z.infer<typeof nextSearchSchema>;
export type ProviderRunResponse = { providerRun?: ProviderRun; error?: string };
export type DuplicateScanStartResponse = {
  status: 'started' | 'busy';
  state: DuplicateScanStatus;
};
export type DuplicateScanStatusResponse = DuplicateScanStatus;
export type DuplicateSettingsResponse = DuplicateSettings;
export type FileStarResponse = {
  status: string;
  stars: number;
  nextStarAt: string | null;
};
export type FavoriteSyncResult = {
  provider: string;
  siteName: string;
  fetched: number;
  added: number;
  removed: number;
  skipped: number;
  errors: string[];
};
export type FavoriteSyncProgress = {
  provider: string;
  siteName: string;
  stage: 'idle' | 'fetching' | 'downloading' | 'deleting' | 'done' | 'error';
  fetched: number;
  total: number;
  processed: number;
  added: number;
  removed: number;
  skipped: number;
  errors: string[];
};
export type FavoriteSyncStatus = {
  status: 'idle' | 'running' | 'done' | 'error';
  message: string;
  startedAt: string | null;
  updatedAt: string;
  progress: { providers: FavoriteSyncProgress[] } | null;
  results: FavoriteSyncResult[];
};
export type FavoriteSyncResponse = {
  status: 'started' | 'busy';
  state: FavoriteSyncStatus;
};
export type CredentialsResponse = { credentials: CredentialSummary[] };
export type CredentialUpdateResponse = { credential: CredentialSummary };

export const appUpdateSchema = z.object({
  current: z.string(),
  /** The release tag, such as "v2.12.0"; null when GitHub could not say. */
  latest: z.string().nullable(),
  newer: z.boolean(),
  /** The release's Markdown notes. */
  notes: z.string(),
  /** Whether this app installs the version itself. */
  installs: z.boolean(),
  url: z.string().url()
});
export type AppUpdate = z.infer<typeof appUpdateSchema>;

export const updateInstallSchema = z.discriminatedUnion('state', [
  z.object({ state: z.literal('idle') }),
  z.object({ state: z.literal('installing'), percent: z.number() }),
  z.object({ state: z.literal('ready') }),
  z.object({ state: z.literal('notReadyYet') }),
  z.object({ state: z.literal('failed') })
]);
export type UpdateInstall = z.infer<typeof updateInstallSchema>;
