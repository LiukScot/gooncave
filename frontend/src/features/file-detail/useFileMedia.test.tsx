// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useFileMedia } from './useFileMedia';
import { readVideoSound, writeVideoSound } from './videoVolume';

import { API_BASE, api, type FileItem } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
const videoRef = { current: null as HTMLVideoElement | null };

function Probe({ file }: { file: FileItem }) {
  const render = useFileMedia(5, videoRef);
  return <>{render(file) as ReactNode}</>;
}

const show = (file: FileItem) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() =>
    root?.render(
      <QueryClientProvider client={new QueryClient()}>
        <Probe file={file} />
      </QueryClientProvider>
    )
  );
};

beforeEach(() => {
  vi.spyOn(api, 'releaseOriginal').mockResolvedValue(undefined);
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  localStorage.clear();
  vi.restoreAllMocks();
});

it('shows a picture from its original', () => {
  show({ id: 'p', path: 'a/cat.jpg', mediaType: 'IMAGE' } as FileItem);
  const img = document.querySelector('img');
  expect(img?.getAttribute('src')).toBe(`${API_BASE}/files/p/content`);
  expect(img?.alt).toBe('a/cat.jpg');
});

it('plays a video at the sound last left and remembers a change', () => {
  writeVideoSound({ volume: 0.25, muted: true });
  show({ id: 'v', path: 'clip.mp4', mediaType: 'VIDEO' } as FileItem);
  const video = document.querySelector('video');
  expect(video).toBe(videoRef.current);
  expect(video?.getAttribute('src')).toBe(`${API_BASE}/files/v/content`);
  expect(video?.volume).toBe(0.25);
  expect(video?.muted).toBe(true);
  act(() => {
    video!.volume = 0.75;
    video!.muted = false;
    video!.dispatchEvent(new Event('volumechange', { bubbles: true }));
  });
  expect(readVideoSound()).toEqual({ volume: 0.75, muted: false });
  act(() => root?.unmount());
  root = null;
  expect(videoRef.current).toBeNull();
});
