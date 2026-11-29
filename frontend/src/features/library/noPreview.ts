import type { FileItem } from '@/api';

/**
 * Why a tile has no preview, in words the person can act on. Null for a picture the site did
 * not refuse, which keeps the plain "image" label.
 */
export const noPreviewReason = (
  file: Pick<FileItem, 'path' | 'mediaType' | 'locationType' | 'favoriteProviders' | 'previewProblem' | 'unreadable'>
): string | null => {
  if (file.previewProblem) return file.previewProblem;
  if (file.mediaType !== 'VIDEO') return null;
  if (file.favoriteProviders?.length) return 'No preview yet. GoonCave is downloading one from the site.';
  if (file.locationType === 'REMOTE') {
    return 'No preview yet. The video is not on this device. Open it to download it.';
  }
  if (file.unreadable) {
    const extension = file.path.split('.').pop()?.toLowerCase();
    return `iPhone cannot make a preview of .${extension} videos. Open the video to watch it.`;
  }
  return 'No preview yet. Open the video to watch it.';
};
