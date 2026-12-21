import { Link } from '@tanstack/react-router';
import { Plus } from 'lucide-react';

import { ConfiguredSiteCard } from '@/features/booru-sites/ConfiguredSiteCard';
import { useBooruSites } from '@/hooks/booru-sites';

/** The configured sites, A to Z, each leading to its own page, and the way to add one. */
export const BooruSitesPanel = ({ className }: { className?: string }) => {
  const sitesQuery = useBooruSites();
  const sites = sitesQuery.data ?? [];
  if (sitesQuery.isLoading) return <div className={className}>Loading booru sites…</div>;
  return (
    <div className={className}>
      {sitesQuery.error ? (
        <div className="alert alert-danger" role="alert">
          {(sitesQuery.error as Error).message}
        </div>
      ) : null}
      {sites.length ? (
        <div className="site-list-wrap mb-3">
          <div className="list-group list-group-segmented site-list">
            {sites.map((site) => (
              <ConfiguredSiteCard key={site.id} site={site} />
            ))}
          </div>
        </div>
      ) : (
        <p className="text-muted-foreground text-sm">Add a site to browse it in Explore and sync your favorites.</p>
      )}
      <Link to="/app/settings/accounts/add" className="btn btn-outline-light">
        <Plus className="size-4" aria-hidden="true" />
        Add site
      </Link>
    </div>
  );
};
