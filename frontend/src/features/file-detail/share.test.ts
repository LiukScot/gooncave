// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from 'vitest';

import type { FetchState } from './fileDetailTypes';
import { canShareFiles, shareLink, shareOrDownloadFile } from './share';

import { api, type FileItem } from '@/api';

const withNavigator = (navigatorStub: unknown) =>
  vi.stubGlobal('navigator', navigatorStub);

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('canShareFiles', () => {
  it('is false when the browser has no canShare at all', () => {
    withNavigator({ share: () => Promise.resolve() });
    expect(canShareFiles()).toBe(false);
  });

  it('is false when canShare rejects a file payload', () => {
    withNavigator({ canShare: () => false });
    expect(canShareFiles()).toBe(false);
  });

  it('is false when canShare throws on the probe', () => {
    withNavigator({
      canShare: () => {
        throw new TypeError('unsupported payload');
      }
    });
    expect(canShareFiles()).toBe(false);
  });

  it('is true when canShare accepts a file payload', () => {
    withNavigator({
      canShare: (data: { files?: File[] }) => Array.isArray(data.files)
    });
    expect(canShareFiles()).toBe(true);
  });
});

describe('shareLink in the app', () => {
  it("uses the app's own sheet, not the page's", async () => {
    const pageShare = vi.fn(() => Promise.resolve());
    withNavigator({ share: pageShare, clipboard: { writeText: vi.fn() } });
    const native = vi.spyOn(api, 'shareLinkNatively').mockResolvedValueOnce(true);
    await expect(shareLink('https://example.invalid/posts/1', 'Post', true)).resolves.toBe('shared');
    expect(native).toHaveBeenCalledWith('https://example.invalid/posts/1');
    expect(pageShare).not.toHaveBeenCalled();
    native.mockResolvedValueOnce(false);
    await expect(shareLink('https://example.invalid/posts/1', 'Post', true)).resolves.toBe('cancelled');
  });

  it('copies the link when the app cannot show its sheet', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    withNavigator({ clipboard: { writeText } });
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    vi.spyOn(api, 'shareLinkNatively').mockRejectedValueOnce(new Error('No window.'));
    await expect(shareLink('https://example.invalid/posts/1', 'Post', true)).resolves.toBe('copied');
    expect(writeText).toHaveBeenCalledWith('https://example.invalid/posts/1');
  });
});

describe('shareOrDownloadFile', () => {
  // Only the fields the share reads.
  const file = { id: 'file-1', sizeBytes: 3 } as FileItem;
  const states: FetchState[] = [];
  const report = (state: FetchState) => states.push(state);
  const downloads: string[] = [];
  const share = (overrides: Partial<Navigator> = {}) => {
    withNavigator({ canShare: () => true, share: vi.fn(() => Promise.resolve()), ...overrides });
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      downloads.push(`${this.download} ${this.href}`);
    });
    vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:shared');
    vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => undefined);
  };

  afterEach(() => {
    states.length = 0;
    downloads.length = 0;
  });

  it("uses the app's own sheet inside the app", async () => {
    share();
    const native = vi.spyOn(api, 'shareFileNatively').mockResolvedValueOnce(true);
    await shareOrDownloadFile(file, 'a.png', true, report);
    expect(native).toHaveBeenCalledWith('file-1');
    expect(states).toEqual([{ loading: true, error: null }, { loading: false, error: null }]);

    native.mockRejectedValueOnce(new Error('No sheet.'));
    await shareOrDownloadFile(file, 'a.png', true, report);
    expect(states.at(-1)).toEqual({ loading: false, error: 'No sheet.' });
    expect(downloads).toEqual([]);
  });

  it('downloads from the server instead of sharing a file that arrived short', async () => {
    const sheet = vi.fn(() => Promise.resolve());
    share({ share: sheet });
    vi.spyOn(api, 'getFileContentBlob').mockResolvedValueOnce(new Blob(['ab']));
    await shareOrDownloadFile(file, 'a.png', false, report);
    expect(sheet).not.toHaveBeenCalled();
    expect(downloads).toEqual([`a.png ${new URL(api.getFileContentUrl('file-1', { download: true }), location.href).href}`]);
    expect(states.at(-1)).toEqual({ loading: false, error: 'Incomplete download (2 of 3 bytes)' });
  });

  it('frees the button before the share sheet opens and downloads nothing once it shared', async () => {
    let shared!: () => void;
    const sheet = vi.fn(() => new Promise<void>((resolve) => { shared = resolve; }));
    share({ share: sheet });
    vi.spyOn(api, 'getFileContentBlob').mockResolvedValueOnce(new Blob(['abc'], { type: 'image/png' }));
    const sharing = shareOrDownloadFile(file, 'a.png', false, report);
    await vi.waitFor(() => expect(sheet).toHaveBeenCalled());
    expect(states.at(-1)).toEqual({ loading: false, error: null });
    shared();
    await sharing;
    expect(downloads).toEqual([]);
  });

  it('leaves a closed share sheet alone and downloads when the sheet refuses the file', async () => {
    share({ share: vi.fn(() => Promise.reject(new DOMException('Closed', 'AbortError'))) });
    vi.spyOn(api, 'getFileContentBlob').mockResolvedValue(new Blob(['abc']));
    await shareOrDownloadFile(file, 'a.png', false, report);
    expect(downloads).toEqual([]);

    share({ share: vi.fn(() => Promise.reject(new TypeError('Not allowed'))) });
    await shareOrDownloadFile(file, 'a.png', false, report);
    expect(downloads).toEqual(['a.png blob:shared']);
    expect(states.at(-1)).toEqual({ loading: false, error: null });
  });

  it('downloads from the server when the file cannot be read', async () => {
    share();
    vi.spyOn(api, 'getFileContentBlob').mockRejectedValueOnce(new Error('Offline.'));
    await shareOrDownloadFile(file, 'a.png', false, report);
    expect(downloads).toHaveLength(1);
    expect(downloads[0]).toContain('file-1');
    expect(states.at(-1)).toEqual({ loading: false, error: 'Offline.' });
  });
});
