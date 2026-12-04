import { afterEach, expect, it, vi } from 'vitest';

import { fillToDepth, type GalleryRequest } from './galleryFetch';
import { GALLERY_MAX_LIMIT } from './galleryPaging';

import { api, type FileItem } from '@/api';

const request: GalleryRequest = {
  sort: 'random',
  tagQuery: 'cat',
  seed: 's1',
  mediaType: 'IMAGE',
  location: 'LOCAL',
  signal: new AbortController().signal
};
const files = (from: number, count: number) =>
  Array.from({ length: count }, (_, i) => ({ id: `f${from + i}` }) as FileItem);

afterEach(() => vi.restoreAllMocks());

it('asks for the pages after the loaded files until the depth is reached', async () => {
  const getFiles = vi
    .spyOn(api, 'getFiles')
    .mockImplementation(async (_sort, _tags, options) => ({
      files: files(options?.offset ?? 0, options?.limit ?? 0)
    }));
  const loaded = files(0, 2);
  const depth = GALLERY_MAX_LIMIT + 5;
  expect(await fillToDepth(request, loaded, depth, () => true)).toBe(true);
  expect(loaded.map((f) => f.id)).toEqual(files(0, depth).map((f) => f.id));
  expect(getFiles).toHaveBeenNthCalledWith(1, 'random', 'cat', {
    limit: GALLERY_MAX_LIMIT,
    offset: 2,
    seed: 's1',
    mediaType: 'IMAGE',
    location: 'LOCAL',
    signal: request.signal
  });
  expect(getFiles).toHaveBeenLastCalledWith('random', 'cat', expect.objectContaining({ limit: 3, offset: GALLERY_MAX_LIMIT + 2 }));
});

it('stops when the server has no more files', async () => {
  vi.spyOn(api, 'getFiles').mockResolvedValue({ files: [] });
  const loaded = files(0, 1);
  expect(await fillToDepth(request, loaded, 10, () => true)).toBe(true);
  expect(loaded).toHaveLength(1);
});

it('gives up once a newer request took over', async () => {
  vi.spyOn(api, 'getFiles').mockResolvedValue({ files: files(5, 1) });
  const loaded = files(0, 1);
  expect(await fillToDepth(request, loaded, 10, () => false)).toBe(false);
  expect(loaded).toHaveLength(1);
});
