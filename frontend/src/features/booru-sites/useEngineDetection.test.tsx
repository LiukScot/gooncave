// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useEngineDetection } from './useEngineDetection';

import type { BooruDetectionResult } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const found = {
  engine: 'danbooru',
  credentialSchema: 'username+apikey',
  supportsSessionCookie: true
} as unknown as BooruDetectionResult;

let root: ReturnType<typeof createRoot> | null = null;
type Detect = (baseUrl: string) => Promise<BooruDetectionResult>;

const mount = (baseUrl: string, onDetect: Detect) => {
  let latest!: ReturnType<typeof useEngineDetection>;
  function Probe({ url }: { url: string }) {
    latest = useEngineDetection(url, onDetect);
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe url={baseUrl} />));
  return {
    get: () => latest,
    type: (url: string) => act(() => root?.render(<Probe url={url} />))
  };
};

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.useRealTimers();
});

it('checks the address once typing pauses, and only the last one typed', async () => {
  const onDetect = vi.fn<Detect>().mockResolvedValue(found);
  const form = mount('https://a.net', onDetect);
  form.type('https://b.net');
  await act(async () => vi.advanceTimersByTimeAsync(600));
  expect(onDetect).toHaveBeenCalledTimes(1);
  expect(onDetect).toHaveBeenCalledWith('https://b.net');
  expect(form.get().detection).toBe(found);
  expect(form.get().detecting).toBe(false);
});

it('says to try again when the check takes too long', async () => {
  const form = mount('https://slow.net', () => new Promise(() => undefined));
  await act(async () => vi.advanceTimersByTimeAsync(600));
  expect(form.get().detecting).toBe(true);
  await act(async () => vi.advanceTimersByTimeAsync(8_000));
  expect(form.get().detectError).toBe('Engine detection timed out. Try again.');
  expect(form.get().detecting).toBe(false);
});

it('shows why the check failed', async () => {
  const form = mount('https://down.net', () => Promise.reject(new Error('unreachable')));
  await act(async () => vi.advanceTimersByTimeAsync(600));
  expect(form.get().detectError).toBe('unreachable');
});
