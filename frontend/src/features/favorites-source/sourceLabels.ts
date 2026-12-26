import type { BooruSite, SourceEntry } from '@/api';

export const canTargetSource = (key: string): boolean => !['wd14', 'manual'].includes(key.trim().toLowerCase());

/** Selectable origin sources; WD14 is a tagger, not an origin site. */
export const mapSourcesWithSiteNames = (
  sources: readonly SourceEntry[],
  booruSites: readonly BooruSite[]
): (SourceEntry & { url?: string })[] => {
  const sites = new Map(booruSites.map(site => [(site.presetKey ?? site.id).toLowerCase(), site]));
  return sources
    .filter((source) => source.key.trim().toLowerCase() !== 'wd14')
    .map((source) => {
      const site = sites.get(source.key.toLowerCase());
      return site ? { ...source, label: site.name, url: site.baseUrl } : source;
    });
};
