// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { BackupFile } from './BackupSettings';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  vi.unstubAllGlobals();
});

it('names the backup after the local day, also while UTC is still on the day before', async () => {
  vi.stubEnv('TZ', 'Europe/Rome');
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-11-28T23:30:00Z') });
  vi.stubGlobal('fetch', vi.fn(async () => new Response('backup')));
  let name = '';
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function click(this: HTMLAnchorElement) {
    name = this.download;
  });
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root?.render(
    <QueryClientProvider client={new QueryClient()}><BackupFile /></QueryClientProvider>
  ));
  const button = [...container.querySelectorAll('button')].find((b) => b.textContent === 'Download backup');
  await act(async () => button?.click());
  await vi.waitFor(() => expect(name).toBe('gooncave-backup-2026-11-29.json.gz'));
});
