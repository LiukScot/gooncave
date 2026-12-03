import type { FetchState } from './fileDetailTypes';

import { api, type FileItem } from '@/api';

/**
 * True when the browser can put a *file* in the share sheet (Web Share
 * Level 2). Browsers that only share text and URLs still expose
 * `navigator.share`, so the probe has to carry a real file: `canShare`
 * inspects the payload, not just the key.
 *
 * The probe type is deliberately an image — every implementation that
 * supports file sharing at all accepts one, while exotic types are
 * rejected per-platform and would understate support.
 */
export const canShareFiles = (): boolean => {
  if (typeof navigator === 'undefined' || !navigator.canShare) return false;
  try {
    return navigator.canShare({
      files: [new File([], 'probe.png', { type: 'image/png' })]
    });
  } catch {
    // Some engines throw instead of returning false on an unsupported
    // payload. Either way the answer is "no file sharing here".
    return false;
  }
};

/**
 * Hands a link to the share sheet, or copies it where there is none or the
 * sheet refuses it. Throws when copying fails too. `native` is the app's own
 * sheet (the `shareSheet` capability): the page's one opens on iPhone as a
 * small panel pinned to the button.
 */
export const shareLink = async (
  url: string,
  title: string,
  native = false
): Promise<'shared' | 'copied' | 'cancelled'> => {
  if (native) {
    try {
      return (await api.shareLinkNatively(url)) ? 'shared' : 'cancelled';
    } catch (err) {
      console.error('[developer] The app share sheet refused a link; copying it instead', err);
    }
  } else if (typeof navigator.share === 'function') {
    try {
      await navigator.share({ title, url });
      return 'shared';
    } catch (err) {
      // Closing the sheet is a choice, not a failure.
      if (err instanceof DOMException && err.name === 'AbortError') {
        return 'cancelled';
      }
      // Any other refusal falls through to copying.
    }
  }
  await navigator.clipboard.writeText(url);
  return 'copied';
};

/**
 * Only reached when the server sent no Content-Type. With no extension to go
 * on it returns '' rather than a wildcard: `video/*` is not a MIME type, and
 * a File built with one is rejected by the iOS share sheet outright instead
 * of falling back to sniffing (issue #303).
 */
const guessMimeType = (filename: string): string => {
  const ext = filename.split('.').pop()?.toLowerCase();
  if (!ext) return '';
  const map: Record<string, string> = {
    jpg: 'image/jpeg',
    jpeg: 'image/jpeg',
    png: 'image/png',
    webp: 'image/webp',
    gif: 'image/gif',
    bmp: 'image/bmp',
    webm: 'video/webm',
    mp4: 'video/mp4',
    mov: 'video/quicktime',
    mkv: 'video/x-matroska'
  };
  return map[ext] ?? 'application/octet-stream';
};

const triggerDownload = (url: string, filename: string): void => {
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  link.rel = 'noopener';
  document.body.appendChild(link);
  link.click();
  link.remove();
};

/**
 * Hands the original of a file to the share sheet, or to the browser's downloader where it cannot
 * share. Reports the share button's state through `report`: loading first, then done or the error.
 */
export async function shareOrDownloadFile(
  file: FileItem,
  fileName: string,
  nativeShare: boolean,
  report: (state: FetchState) => void
): Promise<void> {
  const url = api.getFileContentUrl(file.id, { download: true });
  report({ loading: true, error: null });
  if (nativeShare) {
    try {
      await api.shareFileNatively(file.id);
      report({ loading: false, error: null });
    } catch (err) {
      report({ loading: false, error: (err as Error).message });
    }
    return;
  }
  try {
    const blob = await api.getFileContentBlob(file.id, {
      download: true
    });
    const shared = new File([blob], fileName, {
      type: blob.type || guessMimeType(fileName)
    });
    // A short read still resolves — the receiving app then gets a file it
    // cannot open. Better to hand the URL to the browser's own downloader
    // than to share a truncated video.
    if (file.sizeBytes > 0 && blob.size !== file.sizeBytes) {
      triggerDownload(url, fileName);
      report({
        loading: false,
        error: `Incomplete download (${blob.size} of ${file.sizeBytes} bytes)`
      });
      return;
    }
    if (navigator.canShare?.({ files: [shared] })) {
      // Released before the sheet opens, not after: on iOS the promise
      // below can stay pending for good once the page is backgrounded by
      // the app the user picked, which left the button disabled until the
      // browser was restarted (issue #303). Nothing after this point needs
      // the button held anyway — the sheet is the progress indicator.
      report({ loading: false, error: null });
      try {
        // No `title`/`text`: apps that accept both attach the file *and*
        // post the title as a separate message.
        await navigator.share({ files: [shared] });
        return;
      } catch (shareErr) {
        if (shareErr instanceof DOMException && shareErr.name === 'AbortError') {
          return;
        }
        // share failed — fall through to download
      }
    }
    const blobUrl = URL.createObjectURL(shared);
    triggerDownload(blobUrl, fileName);
    window.setTimeout(() => URL.revokeObjectURL(blobUrl), 2000);
    report({ loading: false, error: null });
  } catch (err) {
    triggerDownload(url, fileName);
    report({ loading: false, error: (err as Error).message });
  }
}
