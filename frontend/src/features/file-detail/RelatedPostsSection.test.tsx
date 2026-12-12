// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { RelatedPostsSection } from './RelatedPostsSection';

import type { RelatedPost } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const show = (props: Parameters<typeof RelatedPostsSection>[0]) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(<RelatedPostsSection {...props} />));
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const post = (remoteId: string, extra: Partial<RelatedPost> = {}) =>
  ({ remoteId, previewUrl: null, sampleUrl: null, isParent: false, isCurrent: false, libraryFileId: null, ...extra }) as RelatedPost;

it('shows nothing for a post that stands alone', () => {
  show({ posts: [], loading: false, expected: false, savedOpenInLibrary: true, onOpen: vi.fn() });
  expect(document.body.textContent).toBe('');
});

it('holds the strip open while relatives known to exist load', () => {
  show({ posts: [], loading: true, expected: true, savedOpenInLibrary: true, onOpen: vi.fn() });
  expect(document.querySelectorAll('.file-detail-relation.is-pending')).toHaveLength(2);
});

it('lists the parent first, marks the open post and opens another', () => {
  const onOpen = vi.fn();
  const parent = post('1', { isParent: true, libraryFileId: 'f1' });
  show({ posts: [parent, post('2', { isCurrent: true }), post('3')], loading: false, expected: true, savedOpenInLibrary: true, onOpen });
  const buttons = [...document.querySelectorAll<HTMLButtonElement>('.file-detail-relation')];
  expect(buttons.map((b) => b.textContent)).toEqual(['no previewparent', 'no preview#2', 'no preview#3']);
  expect(buttons[0].title).toBe('Open post 1 in your library');
  expect(buttons[1].disabled).toBe(true);
  expect(buttons[1].getAttribute('aria-current')).toBe('true');
  expect(buttons[2].title).toBe('Open post 3 in explore');
  act(() => buttons[0].click());
  expect(onOpen).toHaveBeenCalledWith(parent);
});

it('says a saved relative opens in explore where it does not open the Library file', () => {
  show({ posts: [post('1', { isParent: true, libraryFileId: 'f1' })], loading: false, expected: true, savedOpenInLibrary: false, onOpen: vi.fn() });
  expect(document.querySelector<HTMLButtonElement>('.file-detail-relation')?.title).toBe('Open post 1 in explore');
});
