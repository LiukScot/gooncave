import { z } from 'zod';

import { apiExplore } from './apiExplore';
import { API_BASE, apiFetch, handle, jsonHeaders } from './apiHttp';
import {
  appUpdateSchema,
  updateInstallSchema,
  syncSettingsSchema,
  syncStatusSchema,
  googlePageSchema,
  googleSignInSchema,
  originalsSchema,
  keepPreviewSchema,
  trashSettingsSchema,
  trashSchema,
  uploadResultSchema,
  photoAddResultSchema,
  sharedSchema,
  importResultSchema,
  libraryProgressSchema,
  taggingStatusSchema,
  bestQualityStatusSchema,
  deviceProfileSchema,
  type Folder,
  type FileItem,
  type SourceSettings,
  type SourceProgress,
  type CredentialProvider,
  type FoldersResponse,
  type FilesResponse,
  type SourceResponse,
  type TagsResponse,
  type FileSiteInfo,
  type FileSourceText,
  type FileTagRefreshStatus,
  type FileTagRefreshResponse,
  FILE_TAG_REFRESH_POLL_MS,
  type ShortcutsResponse,
  type ExplorePost,
  type ProvidersResponse,
  nextSearchSchema,
  type ProviderRunResponse,
  type FileStarResponse,
  type FavoriteSyncStatus,
  type FavoriteSyncResponse,
  type CredentialsResponse,
  type CredentialUpdateResponse,
} from './apiSchemas';
import { apiSettings } from './apiSettings';

export * from './apiSchemas';
export { API_BASE, extractErrorMessage } from './apiHttp';

/** A URL's search part, or `''`; an option left unset, `0` or blank sends no parameter. */
const searchOf = (values: Record<string, string | number | undefined>): string => {
  const params = new URLSearchParams();
  for (const [name, value] of Object.entries(values)) {
    if (value) params.set(name, String(value));
  }
  const text = params.toString();
  return text ? `?${text}` : '';
};

export const api = {
  getSyncSettings: async () => {
    const response = await apiFetch(`${API_BASE}/sync/settings`);
    return syncSettingsSchema.parse(await handle<unknown>(response));
  },
  /** Checks the folder before saving. Leave `password` out to keep the saved one on the same server. */
  connectSync: async (input: { url: string; username: string; password?: string }) => {
    const response = await apiFetch(`${API_BASE}/sync/settings`, {
      method: 'PUT', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(input)
    });
    return syncSettingsSchema.parse(await handle<unknown>(response));
  },
  disconnectSync: async () => {
    const response = await apiFetch(`${API_BASE}/sync/settings`, { method: 'DELETE' });
    return syncSettingsSchema.parse(await handle<unknown>(response));
  },
  /** Starts the Google sign-in; `open` is the page to open, or null when the system shows it. */
  startGoogleSignIn: async () => {
    const response = await apiFetch(`${API_BASE}/sync/google`, { method: 'POST' });
    return googlePageSchema.parse(await handle<unknown>(response));
  },
  getGoogleSignIn: async () => {
    const response = await apiFetch(`${API_BASE}/sync/google`);
    return googleSignInSchema.parse(await handle<unknown>(response));
  },
  cancelGoogleSignIn: async () => {
    const response = await apiFetch(`${API_BASE}/sync/google`, { method: 'DELETE' });
    return googleSignInSchema.parse(await handle<unknown>(response));
  },
  getSyncStatus: async () => {
    const response = await apiFetch(`${API_BASE}/sync/status`);
    return syncStatusSchema.parse(await handle<unknown>(response));
  },
  getOriginals: async () => {
    const response = await apiFetch(`${API_BASE}/originals`);
    return originalsSchema.parse(await handle<unknown>(response));
  },
  updateOriginals: async (input: { upload?: boolean; keepAll?: boolean }) => {
    const response = await apiFetch(`${API_BASE}/originals`, {
      method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(input)
    });
    return originalsSchema.parse(await handle<unknown>(response));
  },
  /** What `keepAll` would download, and at most what it would free on this device. */
  previewKeepAll: async (keepAll: boolean) => {
    const response = await apiFetch(`${API_BASE}/originals/preview?keepAll=${keepAll}`);
    return keepPreviewSchema.parse(await handle<unknown>(response));
  },
  /** Whether this device keeps the file whatever the Keep every file setting says. */
  getKept: async (fileId: string) => {
    const response = await apiFetch(`${API_BASE}/files/${fileId}/keep`);
    return z.object({ kept: z.boolean() }).parse(await handle<unknown>(response)).kept;
  },
  /**
   * Keeping downloads the original when it is missing, so this resolves once it is here. Not
   * keeping a file this call downloaded frees it again, so the answer says where it is now.
   */
  setKept: async (fileId: string, kept: boolean) => {
    const response = await apiFetch(`${API_BASE}/files/${fileId}/keep`, {
      method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ kept })
    });
    return z
      .object({ kept: z.boolean(), locationType: z.enum(['LOCAL', 'REMOTE']) })
      .parse(await handle<unknown>(response));
  },
  /**
   * Tells the core the person closed the file, so an original that opening it downloaded leaves
   * the device again unless it is kept.
   */
  releaseOriginal: async (fileId: string) => {
    const response = await apiFetch(`${API_BASE}/files/${fileId}/release`, { method: 'POST', keepalive: true });
    if (!response.ok) throw new Error(`The device answered ${response.status}.`);
  },
  /** Why a file's original does not load, from the core's error body; null when it loads now. */
  contentError: async (fileId: string) => {
    const response = await apiFetch(`${API_BASE}/files/${fileId}/content`);
    if (response.ok) {
      await response.body?.cancel();
      return null;
    }
    const body = z.object({ error: z.string() }).safeParse(await response.json().catch(() => null));
    return body.success ? body.data.error : `The device answered ${response.status}.`;
  },
  getTrash: async () => {
    const response = await apiFetch(`${API_BASE}/trash`);
    return trashSchema.parse(await handle<unknown>(response));
  },
  getTrashSettings: async () => {
    const response = await apiFetch(`${API_BASE}/trash/settings`);
    return trashSettingsSchema.parse(await handle<unknown>(response));
  },
  updateTrashSettings: async (enabled: boolean) => {
    const response = await apiFetch(`${API_BASE}/trash/settings`, {
      method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ enabled })
    });
    return trashSettingsSchema.parse(await handle<unknown>(response));
  },
  restoreFile: async (sha256: string) => {
    const response = await apiFetch(`${API_BASE}/trash/${sha256}/restore`, { method: 'POST' });
    await handle<unknown>(response);
  },
  emptyTrash: async () => {
    const response = await apiFetch(`${API_BASE}/trash/empty`, { method: 'POST' });
    await handle<unknown>(response);
  },
  syncNow: async () => {
    const response = await apiFetch(`${API_BASE}/sync/now`, { method: 'POST' });
    await handle<unknown>(response);
  },
  downloadBackup: async () => {
    const response = await apiFetch(`${API_BASE}/backup`);
    if (!response.ok) await handle<unknown>(response);
    return response.blob();
  },
  getLibraryVersion: async () => {
    const response = await apiFetch(`${API_BASE}/library/version`);
    return z.object({ version: z.number() }).parse(await handle<unknown>(response)).version;
  },
  /** Files in the library against files found on disk, and records still waiting for a file. */
  getLibraryProgress: async () => {
    const response = await apiFetch(`${API_BASE}/library/progress`);
    return libraryProgressSchema.parse(await handle<unknown>(response));
  },
  /** Adds and updates records from a backup file; nothing on this device is deleted. */
  importBackup: async (file: File) => {
    const body = new FormData();
    body.append('file', file);
    const response = await apiFetch(`${API_BASE}/backup`, { method: 'POST', body });
    return importResultSchema.parse(await handle<unknown>(response));
  },
  /** Takes over one account of an old GoonCave server from a copy of its database file. */
  importOldDatabase: async (input: { username: string; file: File }) => {
    const body = new FormData();
    body.append('username', input.username);
    body.append('file', input.file);
    const response = await apiFetch(`${API_BASE}/backup/old-database`, { method: 'POST', body });
    return importResultSchema.parse(await handle<unknown>(response));
  },
  getTaggingStatus: async () => {
    const response = await apiFetch(`${API_BASE}/tagging`);
    return taggingStatusSchema.parse(await handle<unknown>(response));
  },
  setTaggingEnabled: async (enabled: boolean) => {
    const response = await apiFetch(`${API_BASE}/tagging`, {
      method: 'PUT', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ enabled })
    });
    return taggingStatusSchema.parse(await handle<unknown>(response));
  },
  getBestQualityStatus: async () => {
    const response = await apiFetch(`${API_BASE}/best-quality/status`);
    return bestQualityStatusSchema.parse(await handle<unknown>(response));
  },
  getReport: async () => {
    const res = await apiFetch(`${API_BASE}/report`);
    const data = await handle<unknown>(res);
    return z.object({ version: z.string(), commit: z.string(), platform: z.string(), schema: z.string(), jobs: z.array(z.string()).max(20), log: z.string(), logging: z.boolean() }).parse(data);
  },
  setLogging: async (enabled: boolean) => {
    const res = await apiFetch(`${API_BASE}/report/logging`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ enabled })
    });
    const data = await handle<unknown>(res);
    return z.object({ logging: z.boolean() }).parse(data).logging;
  },
  getAppUpdate: async () => {
    const res = await apiFetch(`${API_BASE}/update`);
    const data = await handle<unknown>(res);
    return appUpdateSchema.parse(data);
  },
  getUpdateInstall: async () =>
    updateInstallSchema.parse(await handle<unknown>(await apiFetch(`${API_BASE}/update/install`))),
  installUpdate: async () =>
    updateInstallSchema.parse(await handle<unknown>(await apiFetch(`${API_BASE}/update/install`, { method: 'POST' }))),
  restartIntoUpdate: async () => {
    await handle<unknown>(await apiFetch(`${API_BASE}/update/restart`, { method: 'POST' }));
  },
  reportWindowError: async (message: string) => {
    const res = await apiFetch(`${API_BASE}/report/window-error`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ message })
    });
    if (!res.ok) throw new Error(`The app log answered ${res.status}.`);
  },
  getDeviceProfile: async () => {
    const res = await apiFetch(`${API_BASE}/device`);
    const data = await handle<unknown>(res);
    return z.object({ user: deviceProfileSchema }).parse(data).user;
  },
  getFileContentUrl: (fileId: string, options?: { download?: boolean }) => {
    const suffix = options?.download ? '?download=1' : '';
    return `${API_BASE}/files/${fileId}/content${suffix}`;
  },
  getFileContentBlob: async (
    fileId: string,
    options?: { signal?: AbortSignal; download?: boolean }
  ) => {
    const url = api.getFileContentUrl(fileId, { download: options?.download });
    const res = await apiFetch(
      url,
      options?.signal ? { signal: options.signal } : undefined
    );
    // `handle` throws the readable message on an error status.
    if (!res.ok) await handle(res);
    return res.blob();
  },
  getFolders: async (): Promise<Folder[]> => {
    const res = await apiFetch(`${API_BASE}/folders`);
    const data = await handle<FoldersResponse>(res);
    return data.folders;
  },
  /** Copies files into a library folder; files it refuses come back with the reason. */
  uploadFiles: async (folderId: string, files: File[]) => {
    const body = new FormData();
    for (const file of files) body.append('files', file);
    const res = await apiFetch(`${API_BASE}/folders/${folderId}/uploads`, { method: 'POST', body });
    return uploadResultSchema.parse(await handle<unknown>(res));
  },
  /**
   * Opens the iPhone's own share sheet with a library file (`shareSheet` capability). Resolves
   * once the person sends it somewhere (true) or closes the sheet (false).
   */
  shareFileNatively: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/share/files/${encodeURIComponent(fileId)}`, { method: 'POST' });
    return sharedSchema.parse(await handle<unknown>(res)).shared;
  },
  /** As shareFileNatively, with a web address. */
  shareLinkNatively: async (url: string) => {
    const res = await apiFetch(`${API_BASE}/share/link`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ url })
    });
    return sharedSchema.parse(await handle<unknown>(res)).shared;
  },
  /** Opens the iPhone photo picker and adds what the person picks; the picker stays open until they finish. */
  addFromPhotos: async () => {
    const res = await apiFetch(`${API_BASE}/photos/add`, { method: 'POST' });
    return photoAddResultSchema.parse(await handle<unknown>(res));
  },
  getFiles: async (
    sort?: 'mtime_desc' | 'mtime_asc' | 'random' | 'rated',
    tags?: string,
    options?: {
      limit?: number;
      offset?: number;
      seed?: string;
      mediaType?: 'IMAGE' | 'VIDEO';
      location?: 'LOCAL';
      fileId?: string;
      signal?: AbortSignal;
    }
  ): Promise<FilesResponse> => {
    const query = searchOf({
      sort,
      tags: tags?.trim(),
      limit: options?.limit,
      offset: options?.offset,
      seed: options?.seed,
      mediaType: options?.mediaType,
      location: options?.location,
      fileId: options?.fileId
    });
    const res = await apiFetch(
      `${API_BASE}/files${query}`,
      options?.signal ? { signal: options.signal } : undefined
    );
    const data = await handle<FilesResponse>(res);
    return data;
  },
  getFile: async (fileId: string): Promise<FileItem | null> =>
    (await api.getFiles(undefined, undefined, { fileId, limit: 1 })).files[0] ??
    null,
  /** `posts` holds the post behind each key that has one, for History. */
  markRead: async (
    scope: 'post' | 'opened',
    keys: string[],
    posts?: Record<string, Partial<ExplorePost>>
  ) => {
    const res = await apiFetch(`${API_BASE}/read-marks`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ scope, keys, posts })
    });
    return handle<{ marked: number }>(res);
  },
  clearRead: async (scope: 'post' | 'opened') => {
    const res = await apiFetch(`${API_BASE}/read-marks?scope=${scope}`, {
      method: 'DELETE'
    });
    return handle<{ cleared: number }>(res);
  },
  /** `ahead` asks for a queued file's place in the queue, which costs the core a read of all of it. */
  getProviders: async (fileId: string, ahead = false) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/providers${ahead ? '?ahead=true' : ''}`);
    const { providers, nextSearch } = await handle<ProvidersResponse>(res);
    return { providers, nextSearch: nextSearchSchema.nullable().parse(nextSearch) };
  },
  deleteFile: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}`, {
      method: 'DELETE'
    });
    return handle<{ status: string; errors?: string[] }>(res);
  },
  starFile: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/star`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ value: 1 })
    });
    // A refusal also says the file's stars and when the next one can come.
    const refused =
      res.status === 409
        ? ((await res.clone().json().catch(() => null)) as { stars?: unknown; nextStarAt?: unknown } | null)
        : null;
    try {
      return await handle<FileStarResponse>(res);
    } catch (error) {
      if (typeof refused?.stars === 'number' && (typeof refused.nextStarAt === 'string' || refused.nextStarAt === null)) {
        Object.assign(error as Error, { star: { stars: refused.stars, nextStarAt: refused.nextStarAt } });
      }
      throw error;
    }
  },
  runProvider: async (fileId: string, provider: 'saucenao' | 'fluffle') => {
    const res = await apiFetch(
      `${API_BASE}/files/${fileId}/providers/${provider}`,
      {
        method: 'POST'
      }
    );
    return handle<ProviderRunResponse>(res);
  },
  getSources: async () => {
    const res = await apiFetch(`${API_BASE}/sources`);
    return handle<SourceResponse>(res);
  },
  updateSourceSettings: async (settings: SourceSettings) => {
    const payload: {
      display: string[];
      targets: string[];
      displayInitialized?: boolean;
    } = {
      display: settings.display,
      targets: settings.targets
    };
    if (settings.displayInitialized !== undefined) {
      payload.displayInitialized = settings.displayInitialized;
    }
    const res = await apiFetch(`${API_BASE}/sources/settings`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    return handle<{ settings: SourceSettings }>(res);
  },
  searchSourcesAgain: async () => {
    const res = await apiFetch(`${API_BASE}/sources/search-again`, { method: 'POST' });
    return handle<{ progress: SourceProgress }>(res);
  },
  syncFavorites: async (payload?: {
    providers?: string[];
    deleteMissing?: boolean;
  }) => {
    const res = await apiFetch(`${API_BASE}/favorites/sync`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify(payload ?? {})
    });
    return handle<FavoriteSyncResponse>(res);
  },
  cancelFavoritesSync: async () => {
    const res = await apiFetch(`${API_BASE}/favorites/sync/cancel`, {
      method: 'POST'
    });
    return handle<{
      status: 'cancelling' | 'idle';
      state: FavoriteSyncStatus;
    }>(res);
  },
  getFavoritesSyncStatus: async () => {
    const res = await apiFetch(`${API_BASE}/favorites/sync/status`);
    return handle<FavoriteSyncStatus>(res);
  },
  getCredentials: async () => {
    const res = await apiFetch(`${API_BASE}/credentials`);
    const data = await handle<CredentialsResponse>(res);
    return data.credentials;
  },
  updateCredential: async (payload: {
    provider: CredentialProvider;
    username?: string;
    apiKey?: string;
  }) => {
    const res = await apiFetch(`${API_BASE}/credentials`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify(payload)
    });
    const data = await handle<CredentialUpdateResponse>(res);
    return data.credential;
  },
  /** Title and description of the posts a local file was saved from. */
  getFileSourceText: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/source-text`);
    return handle<{ sources: FileSourceText[] }>(res);
  },
  getFileSiteInfo: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/site-info`);
    return handle<{ info: FileSiteInfo | null }>(res);
  },
  getFileTags: async (fileId: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/tags`);
    return handle<TagsResponse>(res);
  },
  refreshFileTags: async (
    fileId: string,
    onStatus?: (status: FileTagRefreshStatus) => void
  ) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/tags/refresh`, {
      method: 'POST'
    });
    let { job } = await handle<FileTagRefreshResponse>(res);
    onStatus?.(job.status);
    while (job.status === 'queued' || job.status === 'running') {
      await new Promise((resolve) =>
        globalThis.setTimeout(resolve, FILE_TAG_REFRESH_POLL_MS)
      );
      const status = await apiFetch(
        `${API_BASE}/files/${fileId}/tags/refresh/${job.id}`
      );
      job = (await handle<FileTagRefreshResponse>(status)).job;
      onStatus?.(job.status);
    }
    if (job.status === 'error') {
      throw new Error(job.error ?? 'Tag refresh failed');
    }
    const refreshed = await apiFetch(`${API_BASE}/files/${fileId}/tags`);
    return handle<TagsResponse>(refreshed);
  },
  addManualTag: async (fileId: string, tag: string, category: string) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/tags/manual`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ tag, category })
    });
    return handle<{ status: string }>(res);
  },
  suppressFileTags: async (fileId: string, tags: string[]) => {
    const res = await apiFetch(`${API_BASE}/files/${fileId}/tags/suppress`, {
      method: 'POST',
      headers: jsonHeaders,
      body: JSON.stringify({ tags })
    });
    return handle<TagsResponse>(res);
  },
  getShortcuts: async () => {
    const res = await apiFetch(`${API_BASE}/settings/shortcuts`);
    return handle<ShortcutsResponse>(res);
  },
  updateShortcuts: async (bindings: Record<string, string>) => {
    const res = await apiFetch(`${API_BASE}/settings/shortcuts`, {
      method: 'PUT',
      headers: jsonHeaders,
      body: JSON.stringify({ bindings })
    });
    return handle<ShortcutsResponse>(res);
  },
  suggestTags: async (
    query: string,
    options?: {
      signal?: AbortSignal;
      /**
       * 'vocabulary' widens beyond the user's own files, for searches that
       * run against remote boorus rather than the library.
       */
      scope?: 'library' | 'vocabulary';
    }
  ) => {
    const params = new URLSearchParams({ q: query });
    if (options?.scope) params.set('scope', options.scope);
    const res = await apiFetch(
      `${API_BASE}/tags/suggest?${params.toString()}`,
      options?.signal ? { signal: options.signal } : undefined
    );
    return z.object({ suggestions: z.array(z.object({ tag: z.string().min(1), files: z.number().int().nonnegative() })).max(50) }).parse(await handle<unknown>(res));
  },
  ...apiExplore,
  ...apiSettings
};
