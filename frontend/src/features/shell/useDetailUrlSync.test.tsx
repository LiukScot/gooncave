// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { toast } from 'sonner';
import { afterEach, expect, it, vi } from 'vitest';

import { useDetailUrlSync, useMirrorOpenFile } from './useDetailUrlSync';

import { api, type FileItem } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

afterEach(() => vi.restoreAllMocks());

const file = (id: string, extra: Partial<FileItem> = {}) => ({ id, ...extra }) as FileItem;

const setup = () => {
  const openFile = vi.fn();
  const closeFile = vi.fn();
  const navigate = vi.fn(async () => undefined);
  const detailEntryPushedRef = { current: false };
  function Probe(props: { urlFileId?: string; selected: FileItem | null; files: FileItem[] }) {
    useDetailUrlSync({
      onGalleryRoute: true,
      urlFileId: props.urlFileId,
      fullscreen: false,
      selectedFile: props.selected,
      galleryFiles: props.files,
      openFile,
      closeFile,
      navigate: navigate as never,
      detailEntryPushedRef
    });
    return null;
  }
  const root = createRoot(document.createElement('div'));
  const render = (props: { urlFileId?: string; selected?: FileItem | null; files?: FileItem[] }) =>
    act(async () => root.render(<Probe urlFileId={props.urlFileId} selected={props.selected ?? null} files={props.files ?? []} />));
  return { openFile, closeFile, navigate, detailEntryPushedRef, render, unmount: () => act(() => root.unmount()) };
};

it('opens a linked file from the loaded pages, or asks the core for it', async () => {
  const loaded = setup();
  await loaded.render({ urlFileId: 'a', files: [file('a')] });
  expect(loaded.openFile).toHaveBeenCalledWith(file('a'));
  loaded.unmount();

  const remote = setup();
  const getFile = vi.spyOn(api, 'getFile').mockResolvedValue(file('b'));
  await remote.render({ urlFileId: 'b' });
  expect(getFile).toHaveBeenCalledExactlyOnceWith('b');
  expect(remote.openFile).toHaveBeenCalledWith(file('b'));
  remote.unmount();
});

it('says a linked file is gone and drops it from the URL', async () => {
  const { navigate, openFile, render, unmount } = setup();
  vi.spyOn(api, 'getFile').mockResolvedValue(undefined as never);
  const error = vi.spyOn(toast, 'error').mockReturnValue('');
  await render({ urlFileId: 'gone' });
  expect(openFile).not.toHaveBeenCalled();
  expect(error).toHaveBeenCalledWith('This file is no longer in your library');
  expect(navigate).toHaveBeenCalledWith({ to: '/app/gallery', replace: true, search: { fileId: undefined, fs: undefined } });
  unmount();
});

it('offers to ask again after a failed lookup, without asking on every gallery update', async () => {
  const { render, unmount } = setup();
  const getFile = vi.spyOn(api, 'getFile').mockRejectedValue(new Error('offline'));
  const error = vi.spyOn(toast, 'error').mockReturnValue('');
  await render({ urlFileId: 'c' });
  await render({ urlFileId: 'c', files: [file('x')] });
  expect(getFile).toHaveBeenCalledTimes(1);
  const retry = (error.mock.calls[0][1] as unknown as { action: { onClick: () => void } }).action.onClick;
  await act(async () => retry());
  expect(getFile).toHaveBeenCalledTimes(2);
  unmount();
});

it('closes the file when the URL loses it and writes the URL when a file opens', async () => {
  const { closeFile, navigate, detailEntryPushedRef, render, unmount } = setup();
  await render({ urlFileId: 'a', files: [file('a')], selected: file('a') });
  await render({ urlFileId: undefined, files: [file('a')], selected: file('a') });
  expect(closeFile).toHaveBeenCalledWith({ syncUrl: false });
  await render({ urlFileId: undefined, files: [file('a')], selected: file('b') });
  expect(navigate).toHaveBeenLastCalledWith({ to: '/app/gallery', replace: false, search: { fileId: 'b', fs: undefined } });
  expect(detailEntryPushedRef.current).toBe(true);
  unmount();
});

it('mirrors the open file star and location onto its tile', async () => {
  const updateFile = vi.fn();
  function Probe({ open }: { open: FileItem | null }) {
    useMirrorOpenFile(open, updateFile);
    return null;
  }
  const root = createRoot(document.createElement('div'));
  await act(async () => root.render(<Probe open={null} />));
  expect(updateFile).not.toHaveBeenCalled();
  await act(async () => root.render(<Probe open={file('a', { stars: 2, nextStarAt: undefined, locationType: 'LOCAL' })} />));
  expect(updateFile).toHaveBeenCalledWith('a', { stars: 2, nextStarAt: null });
  expect(updateFile).toHaveBeenCalledWith('a', { locationType: 'LOCAL' });
  act(() => root.unmount());
});
