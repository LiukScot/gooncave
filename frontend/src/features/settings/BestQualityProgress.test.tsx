// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import type { ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { BestQualityProgress } from './BestQualityProgress';

vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, search }: { children: ReactNode; search: { fileId: string } }) => (
    <a data-file-id={search.fileId}>{children}</a>
  )
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: ReturnType<typeof createRoot> | null = null;
let client: QueryClient | null = null;

const settle = async (predicate: () => boolean) => {
  for (let attempt = 0; attempt < 40; attempt += 1) {
    if (predicate()) return;
    await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
  }
  throw new Error('Expected progress did not appear');
};

function render(body: unknown, status = 200) {
  vi.stubGlobal('fetch', vi.fn(async () => Response.json(body, { status })));
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<QueryClientProvider client={client!}><BestQualityProgress /></QueryClientProvider>));
}

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  client?.clear();
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
});

it('shows what was compared, every outcome and the latest replacement with a link to it', async () => {
  render({
    enabled: true, state: 'waiting', nextRoundAt: null, waitingForWifi: false, pictures: 40, compared: 12,
    outcomes: {
      replaced: 1, 'not-better': 9, 'other-picture': 1, unavailable: 3, queued: 4, failed: 2, 'no-size': 5,
      'other-format': 6, 'other-length': 7, 'other-sound': 8
    },
    recent: [{
      replacedAt: '2026-12-08T15:40:00.000Z', provider: 'e621', fileId: 'file-1',
      before: { width: 800, height: 600, bytes: 120_000, extension: 'jpg' },
      after: { width: 1600, height: 1200, bytes: 2_400_000, extension: 'png' }
    }]
  });
  await settle(() => document.body.textContent!.includes('Best quality progress'));
  const text = document.body.textContent!;
  expect(text).toContain('Waits until the app is not in use');
  expect(text).toContain('12 of 40 files compared at least once.');
  expect(document.querySelector('progress')?.value).toBe(12);
  const outcomes = [...document.querySelectorAll('dt')].map((dt) => `${dt.textContent}=${dt.nextElementSibling?.textContent}`);
  expect(outcomes).toEqual([
    'Replaced=1', 'Not better=9', 'Another picture=1', 'Another format=6', 'Another length=7', 'Another sound=8',
    'Post unavailable=3', 'Site gives no size=5',
    'Better copy waiting to download=4', 'Failed, retried after a day=2'
  ]);
  expect(text).toContain('800×600 JPG');
  expect(text).toContain('→ 1600×1200 PNG');
  expect(text).toContain('from e621');
  expect(document.querySelector('a')?.dataset.fileId).toBe('file-1');
});

it('says when the progress cannot be read', async () => {
  render({ error: 'Database unavailable' }, 500);
  await settle(() => document.querySelector('[role="alert"]') !== null);
  expect(document.body.textContent).toContain('Cannot read the progress');
});

it.each([
  [{ state: 'checking', nextRoundAt: null }, 'Comparing a post now.'],
  [{ state: 'idle', nextRoundAt: Date.parse('2026-12-08T16:10:00Z') }, 'All compared. Looks for new posts'],
  [{ state: 'idle', nextRoundAt: null }, 'Starting.'],
  [{ state: 'idle', nextRoundAt: Date.parse('2026-12-08T16:10:00Z'), waitingForWifi: true }, 'Videos and GIFs wait for Wi-Fi.']
])('says what the worker is doing: %o', async (live, expected) => {
  render({
    enabled: true, pictures: 0, compared: 0, recent: [], waitingForWifi: false,
    outcomes: {
      replaced: 0, 'not-better': 0, 'other-picture': 0, unavailable: 0, queued: 0, failed: 0, 'no-size': 0,
      'other-format': 0, 'other-length': 0, 'other-sound': 0
    }, ...live
  });
  await settle(() => document.body.textContent!.includes('Best quality progress'));
  expect(document.querySelector('[role="status"]')?.textContent).toContain(expected);
  expect(document.querySelector('progress'), 'no bar without pictures').toBeNull();
});
