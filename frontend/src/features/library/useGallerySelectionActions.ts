import { useQueryClient } from '@tanstack/react-query';
import { Star, Tag, Tags as TagsIcon, Trash2 } from 'lucide-react';
import { useState } from 'react';

import { api } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { runBulk } from '@/features/selection/runBulk';
import type { SelectionAction } from '@/features/selection/SelectionBar';
import { queryKeys } from '@/lib/query-keys';

type TagMode = 'add' | 'remove';

/** The bulk actions the selection bar offers for the selected library files. */
export function useGallerySelectionActions({
  selectedIds,
  starsEnabled,
  onStarFile,
  onFileDeleted,
  onDone
}: {
  selectedIds: string[];
  starsEnabled: boolean;
  onStarFile: (fileId: string) => Promise<void>;
  onFileDeleted: (fileId: string) => void;
  /** Leaves selection once tags were applied. */
  onDone: () => void;
}) {
  const confirm = useConfirm();
  const queryClient = useQueryClient();
  const [tagPrompt, setTagPrompt] = useState<TagMode | null>(null);

  const applyTags = async (mode: TagMode, tags: string[]) => {
    setTagPrompt(null);
    await runBulk(mode === 'add' ? 'Tagged' : 'Untagged', selectedIds, async (id) => {
      if (mode === 'add') {
        for (const tag of tags) await api.addManualTag(id, tag, 'general');
      } else {
        await api.suppressFileTags(id, tags);
      }
    }, () => void queryClient.invalidateQueries({ queryKey: queryKeys.files.all }));
    onDone();
  };

  const promptFor = (mode: TagMode) => async () => {
    setTagPrompt(mode);
    return 'keep' as const;
  };

  const actions: SelectionAction[] = [
    ...(starsEnabled
      ? [{ key: 'star', label: 'Give a star', icon: Star, run: () => runBulk('Starred', selectedIds, onStarFile) }]
      : []),
    { key: 'add-tag', label: 'Add tag', icon: Tag, run: promptFor('add') },
    { key: 'remove-tag', label: 'Remove tag', icon: TagsIcon, run: promptFor('remove') },
    {
      key: 'delete',
      label: 'Delete',
      icon: Trash2,
      danger: true,
      run: async () => {
        const count = selectedIds.length;
        const sure = await confirm(
          `Delete ${count} ${count === 1 ? 'file' : 'files'} from every device? Posts they came from may also leave your favorites on sites that sync deletions.`,
          { title: 'Delete files', confirmLabel: 'Delete', destructive: true }
        );
        if (!sure) return 'keep';
        await runBulk('Deleted', selectedIds, async (id) => {
          const result = await api.deleteFile(id);
          if (result.errors?.length) throw new Error(result.errors.join('; '));
          onFileDeleted(id);
        }, () => void queryClient.invalidateQueries({ queryKey: queryKeys.duplicates.all }));
      }
    }
  ];

  return { actions, tagPrompt, applyTags, closeTagPrompt: () => setTagPrompt(null) };
}
