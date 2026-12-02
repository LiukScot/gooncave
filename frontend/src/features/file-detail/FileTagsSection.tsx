import { Pencil, RefreshCw } from 'lucide-react';

import { TagPills } from './DetailSections';
import type { TagEntry, TagGroup } from './FileDetailPanel';

import type { FileTagRefreshStatus } from '@/api';

const TAG_CATEGORIES = [
  'general',
  'artist',
  'character',
  'copyright',
  'species',
  'meta',
  'lore',
  'invalid'
] as const;

export type FileTagsSectionProps = {
  /** The open file, rather than a neighbour sliding in: only it edits and reports progress. */
  active: boolean;
  groups: readonly TagGroup[];
  sourceSummary: string;
  implied: readonly string[];
  editing: boolean;
  loading: boolean;
  refreshStatus: FileTagRefreshStatus | null;
  manualTagInput: string;
  manualTagCategory: string;
  onManualTagInputChange: (value: string) => void;
  onManualTagCategoryChange: (value: string) => void;
  onAddManualTag: () => void;
  onToggleEditing: () => void;
  onRefresh: () => void;
  onRemoveTag: (entry: TagEntry) => void;
  onSelectTag: (tag: string, category: string) => void;
};

function TagsProgress({ loading, refreshStatus }: { loading: boolean; refreshStatus: FileTagRefreshStatus | null }) {
  if (loading) {
    return (
      <div className="text-muted-foreground text-sm mb-2">
        {refreshStatus === 'queued' ? 'Tag refresh queued…' : 'Updating tags…'}
      </div>
    );
  }
  if (refreshStatus === 'done') {
    return <div className="text-muted-foreground text-sm mb-2">Tags updated.</div>;
  }
  return null;
}

/** The tags of a file in the detail view, with the editor that adds, removes and refreshes them. */
export function FileTagsSection({
  active,
  groups,
  sourceSummary,
  implied,
  editing,
  loading,
  refreshStatus,
  manualTagInput,
  manualTagCategory,
  onManualTagInputChange,
  onManualTagCategoryChange,
  onAddManualTag,
  onToggleEditing,
  onRefresh,
  onRemoveTag,
  onSelectTag
}: FileTagsSectionProps) {
  const busy = active && loading;
  return (
    <>
      <div className="file-detail-section-divider" />
      <div className="file-detail-tags file-detail-section mb-4">
        <div className="file-detail-section-head">
          <div className="flex items-center gap-1">
            <div className="uppercase font-semibold file-detail-section-title">
              Tags
            </div>
            <button
              type="button"
              className={`file-detail-ghost-button file-detail-edit-tags-button${
                active && editing ? ' is-active' : ''
              }`}
              onClick={onToggleEditing}
              aria-pressed={active && editing}
              aria-label={editing ? 'Done editing tags' : 'Edit tags'}
              title={editing ? 'Done editing tags' : 'Edit tags'}
            >
              <Pencil aria-hidden="true" />
            </button>
            <button
              type="button"
              className={`file-detail-ghost-button file-detail-refresh-button${busy ? ' is-loading' : ''}`}
              onClick={onRefresh}
              disabled={busy}
              aria-label="Refresh tags"
              title="Refresh tags"
            >
              <RefreshCw aria-hidden="true" />
            </button>
          </div>
        </div>
        <div className="flex flex-wrap gap-2 items-center mb-2">
          <input
            className="form-control form-control-sm bg-background text-foreground border-secondary"
            style={{ maxWidth: 220 }}
            placeholder="Add tag"
            aria-label="Tag name"
            name="manual-tag"
            type="text"
            autoComplete="off"
            value={active ? manualTagInput : ''}
            onChange={(event) => onManualTagInputChange(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                onAddManualTag();
              }
            }}
          />
          <select
            className="form-select form-select-sm bg-background text-foreground border-secondary"
            style={{ maxWidth: 160 }}
            aria-label="Tag category"
            name="manual-tag-category"
            value={manualTagCategory}
            onChange={(event) => onManualTagCategoryChange(event.target.value)}
          >
            {TAG_CATEGORIES.map((category) => (
              <option key={category} value={category}>{category}</option>
            ))}
          </select>
          <button
            className="btn btn-outline-light btn-sm"
            onClick={onAddManualTag}
          >
            Add
          </button>
        </div>
        {active ? <TagsProgress loading={loading} refreshStatus={refreshStatus} /> : null}
        <TagPills
          groups={groups}
          implied={active ? implied : undefined}
          sourceSummary={sourceSummary}
          editing={active && editing}
          onRemoveTag={onRemoveTag}
          onSelectTag={onSelectTag}
        />
      </div>
    </>
  );
}
