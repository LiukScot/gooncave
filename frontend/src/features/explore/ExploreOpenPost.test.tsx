// @vitest-environment happy-dom

import { act, type ComponentProps } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import type { ExploreDetailPanel } from './ExploreDetailPanel';
import { ExploreOpenPost } from './ExploreOpenPost';
import type { ExploreController } from './useExploreController';

import type { ExplorePost } from '@/api';

const panel = vi.hoisted(() => ({ props: null as ComponentProps<typeof ExploreDetailPanel> | null }));
vi.mock('./ExploreDetailPanel', () => ({
  ExploreDetailPanel: (props: ComponentProps<typeof ExploreDetailPanel>) => {
    panel.props = props;
    return null;
  }
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  panel.props = null;
});

const post = { siteId: 'e621', remoteId: '7' } as ExplorePost;

const show = (site: object | undefined) => {
  const ctl = {
    siteById: new Map(site ? [['e621', site]] : []),
    isFavorited: () => true,
    voteOf: () => 1,
    pendingVoteKeys: new Set(['e621:7']),
    pendingFavoriteKey: null,
    votePost: vi.fn(async () => undefined),
    toggleFavorite: vi.fn(async () => undefined),
    selectTag: vi.fn(async () => undefined)
  } as unknown as ExploreController;
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<ExploreOpenPost ctl={ctl} post={post} />));
  return ctl;
};

it('offers what the post’s site allows, and acts on the open post', () => {
  const ctl = show({ supportsVote: true, canVote: false, canFavorite: true });
  expect(panel.props).toMatchObject({
    supportsVote: true,
    canVote: false,
    canFavorite: true,
    favorited: true,
    voted: 1,
    voteBusy: true,
    favoriteBusy: false
  });
  panel.props?.onVote(-1);
  panel.props?.onFavorite();
  panel.props?.onSelectTag('fox', 'species');
  expect(ctl.votePost).toHaveBeenCalledWith(post, -1);
  expect(ctl.toggleFavorite).toHaveBeenCalledWith(post, true);
  expect(ctl.selectTag).toHaveBeenCalledWith('fox', 'species');
});

it('offers nothing for a site no longer configured', () => {
  show(undefined);
  expect(panel.props).toMatchObject({ supportsVote: false, canVote: false, canFavorite: false });
});
