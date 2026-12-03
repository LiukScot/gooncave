// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useOpenFileTags } from './useOpenFileTags';

import type { FileTag } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({
  query: {} as { data?: unknown; error?: Error | null; isLoading?: boolean },
  actionLoading: false,
  notify: vi.fn()
}));
vi.mock('@/hooks/tags', () => ({ useFileTags: () => mocks.query }));
vi.mock('./useFileTagActions', () => ({
  useFileTagActions: () => ({ tagActionLoading: mocks.actionLoading })
}));
vi.mock('@/features/explore/actionToast', () => ({ notifyActionError: mocks.notify }));

let tags: ReturnType<typeof useOpenFileTags>;
let root: ReturnType<typeof createRoot> | null = null;

const open = () => {
  function Probe() {
    tags = useOpenFileTags('file', { site: 'Site' });
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root!.render(<Probe />));
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  mocks.query = {};
  mocks.actionLoading = false;
  vi.clearAllMocks();
});

it('groups the open file\'s tags and keeps what came with them', () => {
  mocks.query = {
    data: {
      tags: [{ tag: 'wolf', category: 'general', source: 'site' } as FileTag],
      implied: ['canine'],
      favoriteSourceLinks: [{ siteId: 'site' }]
    }
  };
  open();
  expect(tags.tagGroups.flatMap((group) => group.tags.map((entry) => entry.tag))).toEqual(['wolf']);
  expect(tags.impliedTags).toEqual(['canine']);
  expect(tags.favoriteSourceLinks).toEqual([{ siteId: 'site' }]);
  expect(tags.tagsLoading).toBe(false);
});

it('is loading while a tag action runs and says why the tags could not load', () => {
  mocks.query = { error: new Error('offline') };
  mocks.actionLoading = true;
  open();
  expect(tags.tagGroups).toEqual([]);
  expect(tags.impliedTags).toEqual([]);
  expect(tags.favoriteSourceLinks).toEqual([]);
  expect(tags.tagsLoading).toBe(true);
  expect(mocks.notify).toHaveBeenCalledWith('Could not update the tags', mocks.query.error);
});
