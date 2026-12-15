import { ChevronRight } from 'lucide-react';
import type { ReactNode } from 'react';

import type { BooruEngineCatalog } from '@/api';
import type { SuggestionPreset } from '@/features/booru-sites/BooruSitesPanelText';
import { engineFeatures } from '@/features/booru-sites/shared';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';

/** The supported sites as rows like the Accounts list, each with what it can do. */
export function SiteSuggestions({
  presets,
  engines,
  onPick
}: {
  presets: readonly SuggestionPreset[];
  engines: BooruEngineCatalog['engines'];
  onPick: (preset: SuggestionPreset) => void;
}) {
  return (
    <div className="site-list-wrap">
      <div className="list-group list-group-segmented site-list">
        {presets.map((preset) => (
          <SiteRow
            key={preset.key}
            logo={<SiteLogo url={preset.baseUrl} className="site-row-logo" />}
            name={preset.name}
            detail={new URL(preset.baseUrl).host}
            features={engineFeatures(engines.find((engine) => engine.type === preset.engine)).join(' · ')}
            onClick={() => onPick(preset)}
          />
        ))}
      </div>
    </div>
  );
}

function SiteRow({
  logo,
  name,
  detail,
  features,
  onClick
}: {
  logo: ReactNode;
  name: string;
  detail: string;
  features: string;
  onClick: () => void;
}) {
  return (
    <button type="button" className="list-group-item flex w-full items-center gap-3 text-left text-foreground" onClick={onClick}>
      {logo}
      <span className="min-w-0 flex-1">
        <span className="block font-medium truncate">{name}</span>
        <span className="block text-muted-foreground text-sm truncate">{detail}</span>
        {features ? <span className="mt-1 block text-muted-foreground text-xs">{features}</span> : null}
      </span>
      <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
    </button>
  );
}
