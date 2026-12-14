import { Link } from '@tanstack/react-router';
import { ChevronRight } from 'lucide-react';

import { firstProblem } from './siteAccess';
import { SiteAccessBadges } from './SiteAccessBadges';

import type { BooruSite } from '@/api';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';

/** One configured site in the list: what works and its first problem, leading to its page. */
export function ConfiguredSiteCard({ site }: { site: BooruSite }) {
  const problem = firstProblem(site.access);
  return (
    <Link
      to="/app/settings/accounts/$siteId"
      params={{ siteId: site.id }}
      className="list-group-item flex items-center gap-3 text-foreground no-underline"
    >
      <SiteLogo url={site.baseUrl} className="site-row-logo" />
      <span className="min-w-0 flex-1">
        <span className="block font-medium truncate">
          {site.name}
          {site.enabled ? null : <span className="text-muted-foreground font-normal"> · off</span>}
        </span>
        <span className="mt-1 block">
          <SiteAccessBadges access={site.access} />
        </span>
        {problem ? <span className="mt-1 block text-muted-foreground text-xs">{problem}</span> : null}
      </span>
      <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
    </Link>
  );
}
