import { Pencil, X } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { toast } from 'sonner';

import { FoldedBox } from '@/components/FoldedBox';

/** Rows of pills shown whole before Show more; one row more is shown whole too. */
export const PILL_ROWS = 8;

/** One entry of a list: the part that shows or opens it, then its remove button. */
export function ListItem({
  className,
  open,
  removeLabel,
  removeDisabled,
  onRemove
}: {
  className: string;
  open: ReactNode;
  removeLabel: string;
  removeDisabled: boolean;
  onRemove: () => void;
}) {
  return (
    <div className={`subscription-item ${className}`}>
      {open}
      <button
        type="button"
        className="subscription-item-remove"
        aria-label={removeLabel}
        title={removeLabel}
        disabled={removeDisabled}
        onClick={onRemove}
      >
        <X className="size-4" aria-hidden="true" />
      </button>
    </div>
  );
}

/**
 * A titled block with how many it shows, folded after `rows` rows; Edit shows the remove buttons.
 * With `text`, a button next to Edit swaps the pills for that text view of the same list; an
 * empty list still shows it, so a list can be pasted in.
 */
export function ListGroup({
  title,
  count,
  rows,
  className,
  text,
  children
}: {
  title: string;
  count: number;
  rows: number;
  className: string;
  text?: ReactNode;
  children: ReactNode;
}) {
  // The remove buttons stay hidden until Edit: one per entry took half of every pill.
  const [editing, setEditing] = useState(false);
  const [asText, setAsText] = useState(false);
  if (count === 0 && !text) return null;
  return (
    <section className={`appearance-group subscription-group${editing ? ' is-editing' : ''}`} aria-label={title}>
      <div className="subscription-group-head">
        <h3 className="appearance-group-title">
          {title} · {count}
        </h3>
        {text ? (
          <button
            type="button"
            className="btn btn-link btn-sm subscription-view-toggle"
            onClick={() => {
              setEditing(false);
              setAsText((current) => !current);
            }}
          >
            {asText ? 'Show as pills' : 'Show as text'}
          </button>
        ) : null}
        {/* The tags' edit button of the detail view; the text view has nothing to remove. */}
        {asText || count === 0 ? null : <button
          type="button"
          className={`file-detail-ghost-button file-detail-edit-tags-button${editing ? ' is-active' : ''}`}
          aria-pressed={editing}
          aria-label={editing ? `Done editing ${title.toLowerCase()}` : `Edit ${title.toLowerCase()}`}
          title={editing ? `Done editing ${title.toLowerCase()}` : `Edit ${title.toLowerCase()}`}
          onClick={() => setEditing((current) => !current)}
        >
          <Pencil aria-hidden="true" />
        </button>}
      </div>
      {asText ? text : count === 0 ? null : (
        <FoldedBox rows={rows} className="subscription-fold">
          <div className={className}>{children}</div>
        </FoldedBox>
      )}
    </section>
  );
}

/**
 * The list as text, one entry per row. `parse` turns the text into entries; the draft is
 * unsaved while they differ from `saved`, and a change saved elsewhere drops it.
 */
export function ListTextEditor({
  id,
  label,
  saveLabel,
  saved,
  saving,
  parse,
  onSave
}: {
  id: string;
  label: string;
  saveLabel: string;
  saved: string[];
  saving: boolean;
  parse: (text: string) => string[];
  onSave: (entries: string[]) => unknown;
}) {
  const savedText = saved.join('\n');
  const [draft, setDraft] = useState<string | null>(null);

  useEffect(() => setDraft(null), [savedText]);

  const value = draft ?? savedText;
  const dirty = parse(value).join('\n') !== savedText;

  return (
    <div>
      <label className="block text-muted-foreground text-xs mb-2" htmlFor={id}>
        {label}
      </label>
      <textarea
        className="form-control mb-2"
        id={id}
        name={id}
        rows={7}
        spellCheck={false}
        value={value}
        onChange={(event) => setDraft(event.target.value)}
      />
      <div className="flex items-center gap-3">
        <button
          className="btn btn-primary btn-sm"
          type="button"
          disabled={!dirty || saving}
          onClick={() => void onSave(parse(value))}
        >
          {saving ? 'Saving…' : saveLabel}
        </button>
        {dirty ? <span className="text-muted-foreground text-xs">Unsaved changes</span> : null}
      </div>
    </div>
  );
}

/** Says what was removed, with an Undo that puts it back; an Undo that fails says why. */
export const offerUndo = (message: string, putBack: () => Promise<unknown>) =>
  toast.success(message, {
    action: {
      label: 'Undo',
      onClick: () => void putBack().catch((error: Error) => toast.error(error.message))
    }
  });

/**
 * `list` with `entry` back where it stood in `before`, the list it was removed from: ahead of the
 * first entry that followed it and is still there, or last. Every change made since stays.
 */
export const putBack = (list: readonly string[], before: readonly string[], entry: string): string[] => {
  if (list.includes(entry)) return [...list];
  const next = before.slice(before.indexOf(entry) + 1).find((other) => list.includes(other));
  const at = next === undefined ? list.length : list.indexOf(next);
  return [...list.slice(0, at), entry, ...list.slice(at)];
};

/**
 * Removes an entry of `list` with `save`, then offers an Undo that puts it back into the list as
 * it is when Undo is pressed: an Undo pressed after other changes keeps them.
 */
export function useRemoveWithUndo(list: string[], save: (next: string[]) => Promise<boolean>) {
  const latest = useRef(list);
  useEffect(() => {
    latest.current = list;
  }, [list]);
  // The list being saved counts at once: what is pressed while a save runs must not undo it.
  const saveLatest = async (next: string[]) => {
    const previous = latest.current;
    latest.current = next;
    const saved = await save(next);
    if (!saved && latest.current === next) latest.current = previous;
    return saved;
  };
  return async (entry: string, message: string) => {
    const before = latest.current;
    if (!(await saveLatest(before.filter((other) => other !== entry)))) return;
    offerUndo(message, () => saveLatest(putBack(latest.current, before, entry)));
  };
}
