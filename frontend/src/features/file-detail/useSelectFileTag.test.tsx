// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useSelectFileTag } from './useFileTagActions';

import { useExploreUiStore } from '@/stores/exploreUiStore';
import { useGalleryUiStore } from '@/stores/galleryUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const mocks = vi.hoisted(() => ({ chooseTag: vi.fn(), navigate: vi.fn() }));
vi.mock('@tanstack/react-router', () => ({ useNavigate: () => mocks.navigate }));
vi.mock('@/features/explore/useTagSubscriptionAction', () => ({ useTagChoice: () => mocks.chooseTag }));

let selectTag: ReturnType<typeof useSelectFileTag>;
let root: ReturnType<typeof createRoot>;
const closeFile = vi.fn();

beforeEach(() => {
  function Probe() {
    selectTag = useSelectFileTag(closeFile);
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root.render(<Probe />));
  useGalleryUiStore.getState().setGalleryTagInput('cat');
});

afterEach(() => {
  act(() => root.unmount());
  vi.clearAllMocks();
});

it('adds the tag to the gallery search and closes the file', async () => {
  mocks.chooseTag.mockResolvedValueOnce('search');
  await selectTag('wolf', 'general');
  expect(useGalleryUiStore.getState().galleryTagQuery).toBe('cat wolf');
  expect(closeFile).toHaveBeenCalledOnce();
});

it('searches Explore for the tag, keeping the file to come back to', async () => {
  mocks.chooseTag.mockResolvedValueOnce('explore');
  await selectTag('wolf', 'general');
  expect(useExploreUiStore.getState().pendingSearch).toBe('wolf');
  expect(mocks.navigate).toHaveBeenCalledWith({ to: '/app/explore', search: { post: undefined } });
  expect(closeFile).not.toHaveBeenCalled();
});

it('does nothing more once the dialog ran another action or closed', async () => {
  mocks.chooseTag.mockResolvedValueOnce(null);
  await selectTag('wolf', 'general');
  expect(closeFile).not.toHaveBeenCalled();
  expect(mocks.navigate).not.toHaveBeenCalled();
});
