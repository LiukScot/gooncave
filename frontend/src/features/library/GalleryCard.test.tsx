// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { cardLabel, GalleryCard } from './GalleryCard';

import type { FileItem } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const file = (overrides: Partial<FileItem> = {}): FileItem => ({
  id: 'file-1',
  folderId: 'folder',
  path: '/library/1.jpg',
  locationType: 'LOCAL',
  sizeBytes: 1,
  mtime: '2026-01-01T00:00:00.000Z',
  sha256: '1',
  phash: null,
  mediaType: 'IMAGE',
  width: 800,
  height: 600,
  durationMs: null,
  thumbPath: null,
  thumbUrl: '/thumbnails/1.jpg',
  stars: 0,
  nextStarAt: null,
  createdAt: '2026-01-01T00:00:00.000Z',
  updatedAt: '2026-01-01T00:00:00.000Z',
  ...overrides
});

let root: ReturnType<typeof createRoot> | null = null;
let host: HTMLElement;

const render = async (item: FileItem, onGiveStar = vi.fn(async () => {})) => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  await act(async () =>
    root?.render(
      <GalleryCard
        stack={{ anchor: item, members: [item] }}
        selected={false}
        sourceSites={[]}
        starsEnabled
        onFileOpen={vi.fn()}
        onGiveStar={onGiveStar}
      />
    )
  );
};
const star = () => host.querySelector<HTMLButtonElement>('[data-test-id="card-star"]')!;

beforeEach(() => {
  vi.stubGlobal('IntersectionObserver', class {
    observe() {}
    disconnect() {}
  });
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('cardLabel', () => {
  it('names the file and then each chip the tile shows', () => {
    expect(cardLabel(file(), true)).toBe('Open /library/1.jpg');
    expect(
      cardLabel(file({ mediaType: 'VIDEO', stars: 1, hasRelations: true, locationType: 'REMOTE' }), true)
    ).toBe('Open /library/1.jpg (video), 1 star, has related posts, not on this device');
  });

  it('leaves out the stars while stars are off', () => {
    expect(cardLabel(file({ stars: 3 }), false)).toBe('Open /library/1.jpg');
  });
});

describe('GalleryCard', () => {
  it('gives a star again once the cooldown ends, without a reload', async () => {
    vi.useFakeTimers();
    await render(file({ stars: 2, nextStarAt: new Date(Date.now() + 60_000).toISOString() }));
    expect(star().disabled).toBe(true);
    expect(star().getAttribute('aria-label')).toBe('Can get a star again in 1h; 2 stars');
    await act(async () => vi.advanceTimersByTime(60_000));
    expect(star().disabled).toBe(false);
    expect(star().getAttribute('aria-label')).toBe('Give a star; 2 stars');
  });

  it('takes one star at a time while the first is on its way', async () => {
    let finish!: () => void;
    const onGiveStar = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    await render(file(), onGiveStar);
    await act(async () => star().click());
    expect(star().disabled).toBe(true);
    await act(async () => star().click());
    expect(onGiveStar).toHaveBeenCalledOnce();
    await act(async () => finish());
    expect(star().disabled).toBe(false);
  });

  it('keeps a star on its way from being sent again once the video starts', async () => {
    let finish!: () => void;
    const onGiveStar = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    await render(file({ mediaType: 'VIDEO' }), onGiveStar);
    await act(async () => star().click());
    await act(async () => host.querySelector<HTMLButtonElement>('[data-test-id="gallery-video-play"]')!.click());
    expect(star().disabled).toBe(true);
    await act(async () => star().click());
    expect(onGiveStar).toHaveBeenCalledOnce();
    await act(async () => finish());
    expect(star().disabled).toBe(false);
  });

  it('marks a file kept on another device and one with related posts', async () => {
    await render(file({ locationType: 'REMOTE', hasRelations: true }));
    expect(host.querySelector('[data-test-id="card-remote"]')).not.toBeNull();
    expect(host.querySelector('[data-test-id="card-relations"]')).not.toBeNull();
  });

  it('moves the star into the player while a video plays', async () => {
    await render(file({ mediaType: 'VIDEO', durationMs: 5_000 }));
    expect(host.textContent).toContain('0:05');
    await act(async () => host.querySelector<HTMLButtonElement>('[data-test-id="gallery-video-play"]')!.click());
    expect(host.querySelector('[data-test-id="gallery-inline-video"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-test-id="card-star"]')).toHaveLength(1);
    expect(host.textContent).not.toContain('0:05');
  });
});
