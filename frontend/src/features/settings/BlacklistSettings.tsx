import { useState } from 'react';

import { parseBlacklistInput } from './blacklist';
import { ListGroup, ListItem, ListTextEditor, offerUndo, PILL_ROWS } from './EditableList';

import { HelpPopover } from '@/components/HelpPopover';
import { TagSearchInput } from '@/features/library/TagSearchInput';
import { PanelMultiChoice } from '@/features/shell/SearchPanel';
import {
  useBlacklistSettings,
  useUpdateBlacklistSettings
} from '@/hooks/settings';
import { useErrorToast } from '@/lib/useErrorToast';

type BlacklistTarget = 'applyToExplore' | 'applyToSubscriptions' | 'applyToGallery';

const TARGETS: {
  key: BlacklistTarget;
  label: string;
}[] = [
  {
    key: 'applyToExplore',
    label: 'Explore'
  },
  {
    key: 'applyToSubscriptions',
    label: 'Subscriptions'
  },
  {
    key: 'applyToGallery',
    label: 'Library'
  }
];

const HELP = 'Hides files and booru results with these tags, except a tag you search for. Paste a list split by spaces or commas.';

export function BlacklistSettings() {
  const settings = useBlacklistSettings();
  const update = useUpdateBlacklistSettings();
  useErrorToast(update.error);
  const tags = settings.tags;
  const [typed, setTyped] = useState('');
  const added = parseBlacklistInput(typed).filter((tag) => !tags.includes(tag));

  const save = async (next: string[]) => {
    try {
      await update.mutateAsync({ tags: next });
      return true;
    } catch {
      // The mutation error is shown as a toast (useErrorToast above).
      return false;
    }
  };

  // A failure keeps the typed text.
  const add = async () => {
    if (added.length === 0) return;
    if (await save([...tags, ...added])) setTyped('');
  };

  const remove = async (tag: string) => {
    const before = tags;
    if (!(await save(tags.filter((entry) => entry !== tag)))) return;
    offerUndo(`“${tag}” is shown again`, () => save(before));
  };

  const toggle = (key: BlacklistTarget) =>
    update.mutate({ [key]: !settings[key] });

  return (
    <div className="col-12">
      <section className="settings-section">
        <form
          className="flex items-center gap-2 mb-3"
          onSubmit={(event) => {
            event.preventDefault();
            void add();
          }}
        >
          <label className="visually-hidden" htmlFor="blacklist-new-tag">
            Tag to hide
          </label>
          <TagSearchInput
            id="blacklist-new-tag"
            scope="vocabulary"
            placeholder="Tags to hide"
            value={typed}
            onChange={setTyped}
            onClear={() => setTyped('')}
            onSubmit={() => void add()}
          />
          <button
            className="btn btn-primary btn-sm shrink-0"
            type="submit"
            disabled={added.length === 0 || update.isPending}
          >
            {typed.trim() && added.length === 0 ? 'Hidden' : 'Hide'}
          </button>
          <HelpPopover text={HELP} />
        </form>

        {tags.length ? (
          <ListGroup
            title="Hidden tags"
            count={tags.length}
            rows={PILL_ROWS}
            className="subscription-pills"
            text={
              <ListTextEditor
                id="blacklist-tags"
                label="One tag per row"
                saveLabel="Save list"
                saved={tags}
                saving={update.isPending}
                parse={parseBlacklistInput}
                onSave={save}
              />
            }
          >
            {tags.map((tag) => (
              <ListItem
                key={tag}
                className="subscription-pill"
                removeLabel={`Show ${tag} again`}
                removeDisabled={update.isPending}
                onRemove={() => void remove(tag)}
                open={
                  <span className="subscription-item-open">
                    <span className="subscription-item-title">{tag}</span>
                  </span>
                }
              />
            ))}
          </ListGroup>
        ) : settings.loaded ? (
          <p className="text-muted-foreground text-sm mb-3">
            Nothing hidden yet. Type a tag above, or paste a list.
          </p>
        ) : null}
      </section>

      <section className="appearance-group">
        <h2 className="appearance-group-title">
          Activate blacklist on
        </h2>
        <PanelMultiChoice
          label="Activate blacklist on"
          options={TARGETS.map(({ key, label }) => ({
            label,
            pressed: settings[key],
            onToggle: () => toggle(key)
          }))}
        />
      </section>
    </div>
  );
}
