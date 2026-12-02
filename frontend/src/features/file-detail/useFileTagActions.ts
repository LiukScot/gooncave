import { useNavigate } from '@tanstack/react-router';
import { useCallback, useEffect, useMemo, useState } from 'react';

import type { TagEntry } from './fileDetailTypes';

import type { FileTagRefreshStatus } from '@/api';
import { useChoose, useConfirm } from '@/components/confirm-dialog';
import { notifyActionError } from '@/features/explore/actionToast';
import { useTagSubscriptionAction } from '@/features/explore/useTagSubscriptionAction';
import { appendTagTerm } from '@/features/library/tagInputTokens';
import { useAddManualTag, useRefreshFileTags, useSuppressFileTags } from '@/hooks/tags';
import { useExploreUiStore } from '@/stores/exploreUiStore';
import { useGalleryUiStore } from '@/stores/galleryUiStore';

/** The last tag action and its file: another file must not show it. */
type TagAction = { fileId: string; loading: boolean; refresh: FileTagRefreshStatus | null };

/** Refreshing, adding and removing the tags of the open file, and the editor that does it. */
export function useFileTagActions(selectedId: string | null) {
  const confirm = useConfirm();
  const addManualTagMutation = useAddManualTag();
  const suppressFileTagsMutation = useSuppressFileTags();
  const { mutateAsync: refreshFileTags } = useRefreshFileTags();
  const [tagAction, setTagAction] = useState<TagAction | null>(null);
  const [tagsEditing, setTagsEditing] = useState(false);
  const [manualTagInput, setManualTagInput] = useState('');
  const [manualTagCategory, setManualTagCategory] = useState('general');

  // "Tags updated." goes away with the file it was shown on.
  useEffect(
    () => () =>
      setTagAction((current) =>
        current?.fileId === selectedId && !current.loading ? null : current
      ),
    [selectedId]
  );
  const shownTagAction = tagAction?.fileId === selectedId ? tagAction : null;

  const runTagAction = useCallback(
    async (fileId: string, action: (onStatus: (refresh: FileTagRefreshStatus) => void) => Promise<unknown>) => {
      const change = (next: { loading: boolean } | { refresh: FileTagRefreshStatus }) =>
        setTagAction((current) => (current?.fileId === fileId ? { ...current, ...next } : current));
      setTagAction({ fileId, loading: true, refresh: null });
      try {
        await action((refresh) => change({ refresh }));
      } catch (err) {
        notifyActionError('Could not update the tags', err);
      }
      change({ loading: false });
    },
    []
  );

  const refreshTags = useCallback(async () => {
    if (!selectedId) return;
    await runTagAction(selectedId, (onStatus) =>
      refreshFileTags({ fileId: selectedId, onStatus })
    );
  }, [selectedId, refreshFileTags, runTagAction]);

  const addManualTag = useCallback(async () => {
    if (!selectedId) return;
    const value = manualTagInput.trim();
    if (!value) return;
    await runTagAction(selectedId, async () => {
      await addManualTagMutation.mutateAsync({
        fileId: selectedId,
        tag: value,
        category: manualTagCategory
      });
      setManualTagInput('');
    });
  }, [selectedId, manualTagInput, manualTagCategory, addManualTagMutation, runTagAction]);

  const removeTag = useCallback(
    async (entry: TagEntry) => {
      if (!selectedId) return;
      // The pill shows one name but can stand for several stored tags, and
      // taking five away on one click without saying so reads as a bug. The
      // dialog names every one it is about to remove.
      const confirmed = await confirm(
        'Remove this tag from this file? The tags refresh button brings it back.',
        {
          title: 'Remove tag',
          confirmLabel: 'Remove',
          destructive: true,
          details: entry.originals.join(', ')
        }
      );
      if (!confirmed) return;
      await runTagAction(selectedId, () =>
        suppressFileTagsMutation.mutateAsync({
          fileId: selectedId,
          tags: [entry.tag]
        })
      );
    },
    [selectedId, suppressFileTagsMutation, confirm, runTagAction]
  );

  const toggleTagsEditing = useCallback(() => setTagsEditing((current) => !current), []);
  // One object for the panel props, which are memoised on it.
  return useMemo(() => ({
    tagActionLoading: shownTagAction?.loading === true,
    tagRefreshStatus: shownTagAction?.refresh ?? null,
    tagsEditing,
    toggleTagsEditing,
    manualTagInput,
    setManualTagInput,
    manualTagCategory,
    setManualTagCategory,
    refreshTags,
    addManualTag,
    removeTag
  }), [shownTagAction, tagsEditing, toggleTagsEditing, manualTagInput, manualTagCategory, refreshTags, addManualTag, removeTag]);
}

/**
 * Runs the gallery search off a tag pill. Search adds the tag to whatever
 * is already in the box rather than replacing it: a query is built one
 * pill at a time, and clearing it is what the box itself is for (#307).
 */
export function useSelectFileTag(closeFile: () => void) {
  const choose = useChoose();
  const navigate = useNavigate();
  const {
    actionFor: subscriptionActionFor,
    blacklistActionFor,
    runAction: runSubscriptionAction
  } = useTagSubscriptionAction();
  return useCallback(
    async (tag: string, category: string) => {
      const mode = await choose('', {
        title: tag,
        copyTitle: true,
        actions: [
          { value: 'search', label: 'Search tag' },
          { value: 'explore', label: 'Search tag in Explore' },
          subscriptionActionFor(tag),
          blacklistActionFor(tag)
        ]
      });
      if (!mode) return;
      if (mode === 'explore') {
        // Pushed, not replaced: Back returns to this file.
        useExploreUiStore.getState().setPendingSearch(tag);
        void navigate({ to: '/app/explore', search: { post: undefined } });
        return;
      }
      if (mode !== 'search') {
        await runSubscriptionAction(mode, tag, category);
        return;
      }
      const gallery = useGalleryUiStore.getState();
      const next = appendTagTerm(gallery.galleryTagInput, tag);
      gallery.setGalleryTagInput(next);
      gallery.setGalleryTagQuery(next);
      closeFile();
    },
    [blacklistActionFor, choose, closeFile, navigate, runSubscriptionAction, subscriptionActionFor]
  );
}
