import { Plus } from 'lucide-react';

import { SUGGESTION_PRESETS } from '@/features/booru-sites/BooruSitesPanelText';
import { SiteLogo } from '@/features/file-detail/SourcesDialog';
import { scrollSidewaysOnWheel } from '@/lib/scrollSidewaysOnWheel';

export type SuggestionPreset = (typeof SUGGESTION_PRESETS)[number];

/** The supported sites as cards to pick from, then a card to add any other address. */
export function SiteSuggestions({
  presets,
  busyEngine,
  onPick,
  onCustom
}: {
  presets: readonly SuggestionPreset[];
  /** An engine whose card is waiting on a click already being handled. */
  busyEngine: SuggestionPreset['engine'] | null;
  onPick: (preset: SuggestionPreset) => void;
  onCustom: () => void;
}) {
  return (
    <div className="file-detail-source-carousel favorites-suggestions-row" ref={scrollSidewaysOnWheel}>
      {presets.map((preset) => (
        <div key={preset.key} className="file-detail-source-card">
          <button
            type="button"
            className="file-detail-source-card-link favorites-suggestion-button"
            disabled={busyEngine === preset.engine}
            aria-busy={busyEngine === preset.engine}
            onClick={() => onPick(preset)}
          >
            <SiteLogo url={preset.baseUrl} />
            <span className="file-detail-source-card-body">
              <span className="text-muted-foreground text-xs uppercase">Suggested</span>
              <span className="font-semibold truncate">{preset.name}</span>
              <span className="text-muted-foreground text-sm truncate">{new URL(preset.baseUrl).host}</span>
            </span>
          </button>
        </div>
      ))}
      <div className="file-detail-source-card">
        <button
          type="button"
          className="file-detail-source-card-link favorites-suggestion-button"
          onClick={onCustom}
        >
          <span className="file-detail-source-logo favorites-suggestion-new" aria-hidden="true">
            <Plus />
          </span>
          <span className="file-detail-source-card-body">
            <span className="text-muted-foreground text-xs uppercase">Custom</span>
            <span className="font-semibold truncate">New site</span>
            <span className="text-muted-foreground text-sm">Any booru address</span>
          </span>
        </button>
      </div>
    </div>
  );
}
