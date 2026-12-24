// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { BackupFile } from './BackupSettings';

const toastError = vi.hoisted(() => vi.fn());
vi.mock('sonner', () => ({ toast: { error: toastError } }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let progress: { scanning: boolean; files: number; found: number; waiting: number };
let importStatus: number;
let root: ReturnType<typeof createRoot>;
let host: HTMLElement;

beforeEach(async () => {
  progress = { scanning: false, files: 10, found: 10, waiting: 618 };
  importStatus = 200;
  vi.stubGlobal('fetch', vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) =>
    init?.method === 'POST'
      ? Response.json(importStatus === 200 ? { applied: 1, waiting: 618 } : { error: 'Not a backup' }, { status: importStatus })
      : Response.json(progress)));
  host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  await act(async () => root.render(
    <QueryClientProvider client={new QueryClient()}><BackupFile /></QueryClientProvider>
  ));
});

afterEach(() => {
  act(() => root.unmount());
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

const importBackup = async () => {
  const picker = host.querySelector<HTMLInputElement>('input[type=file]')!;
  Object.defineProperty(picker, 'files', { value: [new File(['x'], 'backup.json.gz')] });
  await act(async () => picker.dispatchEvent(new Event('change', { bubbles: true })));
};

const shows = (text: string) =>
  vi.waitFor(async () => {
    await act(async () => undefined);
    expect(host.querySelector('[role=status]')?.textContent).toContain(text);
  }, 3000);

it('says nothing about waiting records until a backup is imported', async () => {
  expect(host.querySelector('[role=status]')).toBeNull();
  await importBackup();
  await shows('Tags and stars of files or sites that are not on this device appear when you add them.');
  expect(host.textContent).not.toContain('618');
});

it('says that everything arrived when no record waits', async () => {
  progress.waiting = 0;
  await importBackup();
  await shows('Everything in the file is now on this device.');
});

it('shows how far the library scan is after an import', async () => {
  progress = { scanning: true, files: 4, found: 10, waiting: 618 };
  await importBackup();
  await shows('Reading library files: 4 of 10');
  expect(host.querySelector('progress')?.value).toBe(4);
});

it('counts the files first when the scan has just started', async () => {
  progress = { scanning: true, files: 0, found: 0, waiting: 618 };
  await importBackup();
  await shows('Counting the files in the library folder…');
});

it('reports a failed import and claims nothing', async () => {
  importStatus = 400;
  await importBackup();
  await vi.waitFor(async () => {
    await act(async () => undefined);
    expect(toastError).toHaveBeenCalled();
  }, 3000);
  expect(host.querySelector('[role=status]')).toBeNull();
});

it('names the backup after the local day, also while UTC is still on the day before', async () => {
  vi.stubEnv('TZ', 'Europe/Rome');
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-11-28T23:30:00Z') });
  vi.stubGlobal('fetch', vi.fn(async () => new Response('backup')));
  let name = '';
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function click(this: HTMLAnchorElement) {
    name = this.download;
  });
  const button = [...host.querySelectorAll('button')].find((b) => b.textContent === 'Download backup');
  await act(async () => button?.click());
  await vi.waitFor(() => expect(name).toBe('gooncave-backup-2026-11-29.json.gz'));
});
