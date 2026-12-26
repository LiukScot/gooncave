import type { ProviderMeta } from './fileDetailTypes';
import type { ProviderKind } from './sections';

import type { BooruSite, NextSearch, ProviderRun } from '@/api';

const providerKinds: readonly ProviderKind[] = ['SAUCENAO', 'FLUFFLE'];

type DeleteSite = Pick<
  BooruSite,
  'id' | 'name' | 'presetKey' | 'siteReverseSyncEnabled'
>;

const formatSiteNames = (names: string[]): string => {
  if (names.length < 2) return names[0] ?? '';
  if (names.length === 2) return `${names[0]} and ${names[1]}`;
  return `${names.slice(0, -1).join(', ')}, and ${names.at(-1)}`;
};

/** `trashDays` is null when the trash is off and a delete is for good at once. */
export const deleteFileConfirmation = (
  favoriteProviders: readonly string[] | undefined,
  sites: readonly DeleteSite[],
  sitesKnown = true,
  trashDays: number | null = null
): string => {
  const providerSet = new Set(favoriteProviders ?? []);
  const start = trashDays === null
    ? 'This will delete the file from every device'
    : `This will move the file to the trash on every device. After ${trashDays} days it is deleted for good`;
  if (providerSet.size > 0 && !sitesKnown) {
    return `${start}. Matching posts may also be removed from your remote favorites because site settings could not be verified.`;
  }
  const remoteSites = sites.filter(
    (site) =>
      site.siteReverseSyncEnabled &&
      providerSet.has(site.presetKey ?? site.id)
  );
  if (remoteSites.length === 0) {
    return `${start}.`;
  }
  const many = remoteSites.length > 1;
  const names = formatSiteNames(remoteSites.map((site) => site.name));
  return trashDays === null
    ? `${start} and remove the matching ${many ? 'posts' : 'post'} from your favorites on ${names}.`
    : `${start} and the matching ${many ? 'posts are' : 'post is'} removed from your favorites on ${names}.`;
};

const formatRemaining = (ms: number): string => {
  const totalSeconds = Math.ceil(ms / 1000);
  const days = Math.floor(totalSeconds / 86400);
  const hours = Math.floor((totalSeconds % 86400) / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const parts: string[] = [];
  if (days > 0) parts.push(`${days}d`);
  if (hours > 0 && parts.length < 2) parts.push(`${hours}h`);
  if (days === 0 && minutes > 0 && parts.length < 2) parts.push(`${minutes}m`);
  if (parts.length === 0) return 'under 1m';
  return `in ${parts.join(' ')}`;
};

export const buildProviderMeta = (
  providerInfo: readonly ProviderRun[],
  nextSearch: NextSearch | null
): ProviderMeta => {
  const searched = new Set(providerInfo.map((run) => run.provider));
  const latestRunMs = Math.max(
    0,
    ...providerInfo
      .map((run) => new Date(run.completedAt || run.createdAt).getTime())
      .filter((runMs) => !Number.isNaN(runMs))
  );
  return {
    hasRuns: providerInfo.length > 0,
    missingProviders:
      nextSearch?.state === 'found'
        ? []
        : providerKinds.filter((provider) => !searched.has(provider)),
    latestRunAt: latestRunMs ? new Date(latestRunMs).toISOString() : null
  };
};

const NEXT_SEARCH_TEXT: Record<Exclude<NextSearch['state'], 'scheduled'>, string> = {
  running: 'running now',
  found: 'stopped (source found)',
  stopped: 'retry limit reached. Search again manually',
  off: 'off. Check automatic search in Settings → File sources',
  away: 'off until the original is on this device'
};

export const formatNextSearch = (next: NextSearch | null): string => {
  if (!next) return '—';
  if (next.state !== 'scheduled') return NEXT_SEARCH_TEXT[next.state];
  const remaining = new Date(next.at).getTime() - Date.now();
  if (remaining > 0) return formatRemaining(remaining);
  return next.ahead === undefined ? 'waiting to search' : `queued, ${next.ahead} ahead`;
};
