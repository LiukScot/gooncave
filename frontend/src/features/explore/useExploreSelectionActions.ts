import { ArrowDown, ArrowUp, Heart, HeartOff, Trash2 } from 'lucide-react';
import { toast } from 'sonner';

import { notifyActionError } from './actionToast';
import type { ExploreController } from './useExploreController';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';
import { useConfirm } from '@/components/confirm-dialog';
import { runBulk } from '@/features/selection/runBulk';
import type { SelectionAction } from '@/features/selection/SelectionBar';

const plural = (count: number) => `${count} ${count === 1 ? 'post' : 'posts'}`;

/** The bulk actions the selection bar offers for the selected stacks of posts. */
export function useExploreSelectionActions(
  ctl: ExploreController,
  selectedStacks: ExplorePost[][]
): SelectionAction[] {
  const confirm = useConfirm();
  // History only takes entries out; favorites and votes stay on the post itself.
  const onSite = ctl.sort === 'history'
    ? []
    : selectedStacks.map((stack) => stack[0]).filter((post) => post.siteId !== LIBRARY_SITE_ID);
  const favoritable = onSite.filter((post) => ctl.siteById.get(post.siteId)?.canFavorite);
  const votable = onSite.filter((post) => ctl.siteById.get(post.siteId)?.canVote);
  const unfavorited = favoritable.filter((post) => !ctl.isFavorited(post));
  const favorited = favoritable.filter(ctl.isFavorited);

  const favorite: SelectionAction = {
    key: 'favorite',
    label: 'Favorite',
    icon: Heart,
    run: () => runBulk('Favorited', unfavorited, async (post) => {
      if (!(await ctl.toggleFavorite(post, false))) throw new Error(`${post.siteName} did not take the favorite`);
    })
  };
  const unfavorite: SelectionAction = {
    key: 'unfavorite',
    label: 'Unfavorite',
    icon: HeartOff,
    danger: true,
    run: async () => {
      const sure = await confirm(
        `Unfavorite ${plural(favorited.length)}? Their saved copies leave the library.`,
        { confirmLabel: 'Unfavorite', destructive: true }
      );
      if (!sure) return 'keep';
      await runBulk('Unfavorited', favorited, async (post) => {
        if (!(await ctl.toggleFavorite(post, true))) throw new Error(`${post.siteName} did not drop the favorite`);
      });
    }
  };
  const votes = ([1, -1] as const).flatMap((score): SelectionAction[] => {
    const targets = votable.filter((post) => ctl.voteOf(post) !== score);
    if (targets.length === 0) return [];
    return [{
      key: score === 1 ? 'vote-up' : 'vote-down',
      label: score === 1 ? 'Vote up' : 'Vote down',
      icon: score === 1 ? ArrowUp : ArrowDown,
      run: () => runBulk(score === 1 ? 'Voted up' : 'Voted down', targets, async (post) => {
        if (!(await ctl.votePost(post, score))) throw new Error(`${post.siteName} did not take the vote`);
      })
    }];
  });
  const removeFromHistory: SelectionAction = {
    key: 'remove-history',
    label: 'Remove from History',
    icon: Trash2,
    danger: true,
    run: async () => {
      const count = selectedStacks.length;
      const sure = await confirm(
        `Remove ${plural(count)} from History? They count as unread again.`,
        { confirmLabel: 'Remove', destructive: true }
      );
      if (!sure) return 'keep';
      try {
        await ctl.removeFromHistory(selectedStacks.flat());
        toast.success(`Removed ${count} from History`);
      } catch (error) {
        notifyActionError('Could not remove the posts from History', error);
      }
    }
  };

  return [
    ...(unfavorited.length > 0 ? [favorite] : []),
    ...(favorited.length > 0 ? [unfavorite] : []),
    ...votes,
    ...(ctl.sort === 'history' ? [removeFromHistory] : [])
  ];
}
