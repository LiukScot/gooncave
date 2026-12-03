import type {
  CredentialProvider,
  CredentialSummary,
  FavoriteSyncStatus,
  SourceProgress
} from '@/api';

export type FetchState = { loading: boolean; error: string | null };

const canonicalSources: Record<string, string> = {
  'e621.net': 'e621',
  'www.e621.net': 'e621',
  'static1.e621.net': 'e621',
  'static2.e621.net': 'e621',
  'static3.e621.net': 'e621',
  'static4.e621.net': 'e621',
  'danbooru.donmai.us': 'danbooru',
  'www.danbooru.donmai.us': 'danbooru'
};

/** One key per source, whichever of its hosts named it: `static1.e621.net` is `e621`. */
export const canonicalizeSourceKey = (value: string): string => {
  const key = value.trim().toLowerCase();
  if (canonicalSources[key]) return canonicalSources[key];
  if (key.endsWith('.e621.net')) return 'e621';
  return key;
};

/** SauceNAO needs only its key; the boorus need a username beside it. */
export const isCredentialReady = (
  provider: CredentialProvider,
  credential: CredentialSummary | undefined
): boolean => {
  if (!credential) return false;
  if (provider === 'SAUCENAO') return credential.hasApiKey;
  return Boolean(credential.username) && credential.hasApiKey;
};

/** `keys` as canonical keys, with `key` added when it was missing and removed when it was there. */
export const toggledKeys = (keys: Iterable<string>, key: string): string[] => {
  const next = new Set(Array.from(keys, canonicalizeSourceKey));
  const normalized = canonicalizeSourceKey(key);
  if (!next.delete(normalized)) next.add(normalized);
  return Array.from(next);
};

/** The bar's matched, failed and pending widths, in percent of every source run. */
export const progressSegments = ({ total, matched, failed }: SourceProgress) => {
  if (!total) return { matched: 0, failed: 0, pending: 0 };
  const matchedPct = (matched / total) * 100;
  const failedPct = (failed / total) * 100;
  return { matched: matchedPct, failed: failedPct, pending: Math.max(0, 100 - matchedPct - failedPct) };
};

/** Every site's sync errors, each under its site's name. */
export const favoritesErrorsOf = (status: FavoriteSyncStatus | null): string[] =>
  (status?.results ?? []).flatMap((entry) => entry.errors.map((error) => `${entry.siteName}: ${error}`));

/** How far the sync has read, as a whole percent, or null before any site has a total. */
export const favoritesProgressOf = (status: FavoriteSyncStatus | null): number | null => {
  const providers = status?.progress?.providers ?? [];
  const total = providers.reduce((sum, entry) => sum + (entry.total || 0), 0);
  if (!total) return null;
  const processed = providers.reduce(
    (sum, entry) => sum + Math.min(entry.processed || 0, entry.total || 0),
    0
  );
  return Math.min(100, Math.round((processed / total) * 100));
};

/**
 * What to send for `provider` from the typed fields: trimmed, without a username for SauceNAO,
 * and null when nothing was typed.
 */
export const credentialPayload = (
  provider: CredentialProvider,
  input: { username: string; apiKey: string }
): { provider: CredentialProvider; username?: string; apiKey?: string } | null => {
  const username = provider === 'SAUCENAO' ? '' : input.username.trim();
  const apiKey = input.apiKey.trim();
  if (!username && !apiKey) return null;
  return { provider, ...(username ? { username } : {}), ...(apiKey ? { apiKey } : {}) };
};

/** Runs `work` with `setState` loading until it ends, then empty or holding its error. */
export const tracked = async (
  setState: (state: FetchState) => void,
  work: () => Promise<unknown>
): Promise<void> => {
  setState({ loading: true, error: null });
  try {
    await work();
    setState({ loading: false, error: null });
  } catch (err) {
    setState({ loading: false, error: (err as Error).message });
  }
};
