// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useOpenLibraryAside } from './useOpenLibraryAside';

import { api, type FileItem } from '@/api';
import { useExploreUiStore } from '@/stores/exploreUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.restoreAllMocks();
});

const loaded = { id: 'loaded' } as FileItem;
const markAside = vi.fn();
const openFile = vi.fn();

const render = (enabled: boolean) => {
  function Probe() {
    useOpenLibraryAside({ enabled, galleryFiles: [loaded], markAside, openFile });
    return null;
  }
  root ??= createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
};
const openAside = () => useExploreUiStore.getState().openLibraryAside;

it('opens a loaded file, or one asked of the library, beside the open one', async () => {
  const fetched = { id: 'fetched' } as FileItem;
  const getFile = vi.spyOn(api, 'getFile').mockImplementation(async (id) => (id === 'fetched' ? fetched : null));
  render(true);

  expect(await openAside()!('loaded')).toBe(true);
  expect(getFile).not.toHaveBeenCalled();
  expect(await openAside()!('fetched')).toBe(true);
  expect(markAside).toHaveBeenLastCalledWith('fetched');
  expect(openFile).toHaveBeenLastCalledWith(fetched);
  expect(await openAside()!('gone')).toBe(false);
  expect(openFile).toHaveBeenCalledTimes(2);
});

it('offers nothing while no Gallery file is open, nor after the view goes', () => {
  render(false);
  expect(openAside()).toBeNull();
  render(true);
  expect(openAside()).not.toBeNull();
  act(() => root?.unmount());
  root = null;
  expect(openAside()).toBeNull();
});
