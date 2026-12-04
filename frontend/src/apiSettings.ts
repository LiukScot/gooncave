import { API_BASE, apiFetch, handle, jsonHeaders } from './apiHttp';
import {
  type ExtraSettings,
  type BlacklistSettings,
  type SubscriptionTargets,
  type SubscriptionSettings,
  type PoolSubscription,
  type DuplicateSettings,
  type DuplicatePolicyRun,
  type DuplicateScanOptions,
  type BooruEngineType,
  type TagRefreshProgress,
  type BooruSite,
  type BooruDetectionResult,
  type BooruEngineCatalog,
  type DuplicateScanStartResponse,
  type DuplicateScanStatusResponse,
  type DuplicateSettingsResponse,
} from './apiSchemas';
/** Duplicates, settings, subscriptions and booru sites. */
export const apiSettings = {
  startDuplicateScan: async (options?: DuplicateScanOptions) => {
    const { intent = 'manual', ...scanOptions } = options ?? {};
    const res = await apiFetch(`${API_BASE}/duplicates/scan/start`, {
      method: 'POST',
      headers: {
        ...jsonHeaders,
        'X-Duplicate-Scan-Intent': intent
      },
      body: JSON.stringify(scanOptions)
    });
    return handle<DuplicateScanStartResponse>(res);
  },
  getDuplicateScanStatus: async () => {
    const res = await apiFetch(`${API_BASE}/duplicates/scan/status`);
    return handle<DuplicateScanStatusResponse>(res);
  },
  getDuplicateSettings: async () => {
    const res = await apiFetch(`${API_BASE}/duplicates/settings`);
    return handle<DuplicateSettingsResponse>(res);
  },
  updateDuplicateSettings: async (settings: { enabled: false }) => {
    const res = await apiFetch(`${API_BASE}/duplicates/settings`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(settings)
    });
    return handle<DuplicateSettingsResponse>(res);
  },
  getDuplicateThumbnails: async () => {
    const res = await apiFetch(`${API_BASE}/duplicates/thumbnails`);
    return handle<{ enabled: boolean }>(res);
  },
  updateDuplicateThumbnails: async (enabled: boolean) => {
    const res = await apiFetch(`${API_BASE}/duplicates/thumbnails`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify({ enabled })
    });
    return handle<{ enabled: boolean }>(res);
  },
  previewDuplicatePolicy: async (input: {
    style: Exclude<DuplicateSettings['style'], null>;
    preferredProviders: string[];
  }) => {
    const res = await apiFetch(`${API_BASE}/duplicates/policy/preview`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(input)
    });
    return handle<DuplicatePolicyRun>(res);
  },
  confirmDuplicatePolicy: async (previewId: string) => {
    const res = await apiFetch(`${API_BASE}/duplicates/policy/confirm`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ previewId })
    });
    return handle<{ status: 'queued' }>(res);
  },
  getDuplicatePolicyStatus: async () => {
    const res = await apiFetch(`${API_BASE}/duplicates/policy/status`);
    return handle<{ latestRun: DuplicatePolicyRun | null; queued: boolean }>(res);
  },
  retryDuplicatePolicy: async () => {
    const res = await apiFetch(`${API_BASE}/duplicates/policy/retry`, {
      method: 'POST'
    });
    return handle<{ status: 'queued' }>(res);
  },
  /** Whether the one-time repair of favorite links is running, and how far it has got (0 to 100). */
  getLibraryRepair: async () => {
    const res = await apiFetch(`${API_BASE}/duplicates/favorites/recheck`);
    return handle<{ running: boolean; percent: number }>(res);
  },
  getExtraSettings: async () => {
    const res = await apiFetch(`${API_BASE}/settings/extra`);
    return handle<ExtraSettings>(res);
  },
  /** Bytes the cache of loaded posts and pictures holds on this device. */
  getCacheUsage: async () => {
    const res = await apiFetch(`${API_BASE}/cache`);
    return handle<{ bytes: number }>(res);
  },
  /** The last searches made in Explore, newest first; shared between devices. */
  getRecentSearches: async () => {
    const res = await apiFetch(`${API_BASE}/settings/explore`);
    return (await handle<{ recentSearches: string[] }>(res)).recentSearches;
  },
  setRecentSearches: async (recentSearches: string[]) => {
    const res = await apiFetch(`${API_BASE}/settings/explore`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify({ recentSearches })
    });
    return (await handle<{ recentSearches: string[] }>(res)).recentSearches;
  },
  getBlacklist: async () => {
    const res = await apiFetch(`${API_BASE}/settings/blacklist`);
    return handle<BlacklistSettings>(res);
  },
  getSubscriptions: async () => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions`);
    return handle<SubscriptionSettings>(res);
  },
  getSubscriptionTags: async () => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/tags`);
    return handle<SubscriptionTargets>(res);
  },
  updateSubscriptionTags: async (tags: string[]) => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/tags`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify({ tags })
    });
    return handle<{ tags: string[] }>(res);
  },
  /**
   * Adds one entry: `tag` (a booru's name for it) or `search` (kept as typed). The core follows
   * a single artist name as an artist; `artist` says the caller knows it is one.
   */
  addSubscriptionTag: async (
    entry: { tag: string; artist?: boolean } | { search: string }
  ) => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/tags`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(entry)
    });
    return handle<SubscriptionTargets>(res);
  },
  getSubscriptionPools: async () => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/pools`);
    return handle<{ pools: PoolSubscription[] }>(res);
  },
  subscribePool: async (siteId: string, poolId: string) => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/pools`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ siteId, poolId })
    });
    return handle<{ pools: PoolSubscription[] }>(res);
  },
  unsubscribePool: async (siteId: string, poolId: string) => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/pools`, {
      method: 'DELETE',
      headers: jsonHeaders,
      body: JSON.stringify({ siteId, poolId })
    });
    return handle<{ pools: PoolSubscription[] }>(res);
  },
  subscribeArtist: async (artist: string) => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/artists`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ artist })
    });
    return handle<SubscriptionSettings>(res);
  },
  unsubscribeArtist: async (artist: string) => {
    const res = await apiFetch(`${API_BASE}/settings/subscriptions/artists`, {
      method: 'DELETE',
      headers: jsonHeaders,
      body: JSON.stringify({ artist })
    });
    return handle<SubscriptionSettings>(res);
  },
  updateBlacklist: async (patch: Partial<BlacklistSettings>) => {
    const res = await apiFetch(`${API_BASE}/settings/blacklist`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(patch)
    });
    return handle<BlacklistSettings>(res);
  },
  updateExtraSettings: async (settings: Partial<ExtraSettings>) => {
    const res = await apiFetch(`${API_BASE}/settings/extra`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(settings)
    });
    return handle<ExtraSettings>(res);
  },
  getBooruSites: async () => {
    const res = await apiFetch(`${API_BASE}/booru-sites`);
    const data = await handle<{ sites: BooruSite[] }>(res);
    return data.sites;
  },
  getBooruEngineCatalog: async () => {
    const res = await apiFetch(`${API_BASE}/booru-sites/engines`);
    return handle<BooruEngineCatalog>(res);
  },
  detectBooruEngine: async (baseUrl: string) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/detect`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ baseUrl })
    });
    if (res.status === 422 || res.status === 502) {
      return (await res.json()) as BooruDetectionResult;
    }
    return handle<BooruDetectionResult>(res);
  },
  createBooruSite: async (payload: {
    name: string;
    engine: BooruEngineType;
    baseUrl: string;
    username?: string | null;
    apiKey?: string | null;
    sessionCookie?: string | null;
    siteAutoSyncMidnight?: boolean;
    siteReverseSyncEnabled?: boolean;
    siteAutoFavEnabled?: boolean;
    enabled?: boolean;
  }) => {
    const res = await apiFetch(`${API_BASE}/booru-sites`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    const data = await handle<{ site: BooruSite }>(res);
    return data.site;
  },
  updateBooruSite: async (
    id: string,
    payload: Partial<{
      name: string;
      username: string | null;
      apiKey: string | null;
      sessionCookie: string | null;
      enabled: boolean;
      siteAutoSyncMidnight: boolean;
      siteReverseSyncEnabled: boolean;
      siteAutoFavEnabled: boolean;
      engine: BooruEngineType;
      baseUrl: string;
    }>
  ) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/${id}`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    const data = await handle<{ site: BooruSite }>(res);
    return data.site;
  },
  /** The library posts removing the site takes with it. */
  getBooruSiteRemoval: async (id: string) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/${id}/removal`);
    return handle<{ onlineOnly: number; downloaded: number }>(res);
  },
  deleteBooruSite: async (
    id: string,
    downloaded: 'keep' | 'delete' = 'keep'
  ) => {
    const res = await apiFetch(
      `${API_BASE}/booru-sites/${id}?downloaded=${downloaded}`,
      { method: 'DELETE' }
    );
    return handle<{ ok: boolean }>(res);
  },
  refreshBooruSiteTags: async (id: string) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/${id}/tags/refresh`, {
      method: 'POST'
    });
    return handle<{ status: 'started' | 'busy'; progress: TagRefreshProgress }>(
      res
    );
  },
  getBooruTagRefresh: async () => {
    const res = await apiFetch(`${API_BASE}/booru-sites/tags/refresh`);
    return handle<TagRefreshProgress>(res);
  },
  cancelBooruTagRefresh: async () => {
    const res = await apiFetch(`${API_BASE}/booru-sites/tags/refresh/cancel`, {
      method: 'POST'
    });
    return handle<{ cancelled: boolean }>(res);
  },
  /** Opens the desktop app's sign-in window; null fields mean the window was closed. */
  signInBooruSite: async (id: string) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/${id}/sign-in`, {
      method: 'POST'
    });
    return handle<{ sessionCookie: string | null; username: string | null }>(
      res
    );
  },
  testBooruSite: async (id: string) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/${id}/test`, {
      method: 'POST'
    });
    return handle<{
      ok: boolean;
      status?: number;
      error?: string;
      cookie?: { ok: boolean; error?: string };
    }>(res);
  },
  reorderBooruSites: async (orderedIds: string[]) => {
    const res = await apiFetch(`${API_BASE}/booru-sites/reorder`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ orderedIds })
    });
    const data = await handle<{ sites: BooruSite[] }>(res);
    return data.sites;
  }
};
