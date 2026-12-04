import { GALLERY_MAX_LIMIT } from './galleryPaging';
import type { GallerySort } from './GalleryView';

import { api, type FileItem, type FilesResponse } from '@/api';

/** One gallery search as the server is asked for it; every page of it shares these. */
export type GalleryRequest = {
  sort: GallerySort;
  tagQuery: string;
  /** Only for the random order. */
  seed: string | undefined;
  mediaType: 'IMAGE' | 'VIDEO' | undefined;
  location: 'LOCAL' | undefined;
  signal: AbortSignal;
};

export const fetchGalleryFiles = (
  request: GalleryRequest,
  limit: number,
  offset: number
): Promise<FilesResponse> =>
  api.getFiles(request.sort, request.tagQuery, {
    limit,
    offset,
    seed: request.seed,
    mediaType: request.mediaType,
    location: request.location,
    signal: request.signal
  });

/**
 * Asks for the pages after `files` until it holds `depth` files or the server has no more,
 * appending them to `files`. Returns false as soon as `isCurrent` says a newer request took over.
 */
export async function fillToDepth(
  request: GalleryRequest,
  files: FileItem[],
  depth: number,
  isCurrent: () => boolean
): Promise<boolean> {
  while (files.length < depth) {
    const page = await fetchGalleryFiles(
      request,
      Math.min(GALLERY_MAX_LIMIT, depth - files.length),
      files.length
    );
    if (!isCurrent()) return false;
    if (!page.files.length) break;
    files.push(...page.files);
  }
  return true;
}
