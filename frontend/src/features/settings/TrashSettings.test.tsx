// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, type ReactElement } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { TrashSettings, TrashToggle } from './TrashSettings';

const api = vi.hoisted(() => ({
  getTrash: vi.fn(),
  getTrashSettings: vi.fn(),
  updateTrashSettings: vi.fn(),
  restoreFile: vi.fn(),
  emptyTrash: vi.fn()
}));
const confirm = vi.hoisted(() => vi.fn());
const toastError = vi.hoisted(() => vi.fn());
vi.mock('@/api', () => ({ API_BASE: '/api', api }));
vi.mock('@/components/confirm-dialog', () => ({ useConfirm: () => confirm }));
vi.mock('sonner', () => ({ toast: { error: toastError } }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let client: QueryClient;

const DAY = 24 * 60 * 60 * 1000;
const NOW = new Date('2026-12-02T12:00:00Z').getTime();
const file = (name: string, daysLeft: number) => ({
  sha256: name,
  path: `/library/${name}.png`,
  thumbUrl: null,
  purgeAt: new Date(NOW + daysLeft * DAY - 1000).toISOString()
});

const render = async (view: ReactElement) => {
  const host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}>{view}</QueryClientProvider>));
  await act(async () => vi.waitFor(() => expect(host.querySelector('[role="status"]')).toBeNull()));
  return host;
};
const button = (host: HTMLElement, name: string) => {
  const found = [...host.querySelectorAll('button')].find((each) => each.textContent === name);
  if (!found) throw new Error(`No button "${name}"`);
  return found;
};

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(NOW);
  for (const mock of Object.values(api)) mock.mockReset();
  confirm.mockReset();
  toastError.mockReset();
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
});

describe('TrashSettings', () => {
  it('lists each file with the days it has left', async () => {
    api.getTrash.mockResolvedValue({ days: 14, files: [file('cat', 1), file('dog', 9), file('old', 0)] });
    const host = await render(<TrashSettings />);
    const rows = [...host.querySelectorAll('li')].map((row) => row.textContent);
    expect(rows).toEqual([
      'cat.png1 day leftRestore',
      'dog.png9 days leftRestore',
      'old.pngDeleted for good on the next checkRestore'
    ]);
    expect(host.textContent).toContain('stay here for 14 days');
  });

  it('says when the trash is empty and offers no Empty trash', async () => {
    api.getTrash.mockResolvedValue({ days: 14, files: [] });
    const host = await render(<TrashSettings />);
    expect(host.textContent).toContain('The trash is empty.');
    expect([...host.querySelectorAll('button')]).toHaveLength(0);
  });

  it('restores a file and reloads the trash and the gallery', async () => {
    api.getTrash.mockResolvedValue({ days: 14, files: [file('cat', 3)] });
    api.restoreFile.mockResolvedValue(undefined);
    const host = await render(<TrashSettings />);
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    await act(async () => button(host, 'Restore').click());
    await act(async () => vi.waitFor(() => expect(invalidate).toHaveBeenCalledTimes(2)));
    expect(api.restoreFile.mock.calls[0][0]).toBe('cat');
  });

  it('empties the trash only after the person confirms', async () => {
    api.getTrash.mockResolvedValue({ days: 14, files: [file('cat', 3), file('dog', 3)] });
    api.emptyTrash.mockResolvedValue(undefined);
    confirm.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const host = await render(<TrashSettings />);

    await act(async () => button(host, 'Empty trash').click());
    expect(confirm).toHaveBeenCalledWith(
      'Deletes these 2 files for good on every device.',
      expect.objectContaining({ destructive: true })
    );
    expect(api.emptyTrash).not.toHaveBeenCalled();

    await act(async () => button(host, 'Empty trash').click());
    await act(async () => vi.waitFor(() => expect(api.emptyTrash).toHaveBeenCalledOnce()));
  });

  it('shows a failed restore as a toast', async () => {
    api.getTrash.mockResolvedValue({ days: 14, files: [file('cat', 3)] });
    api.restoreFile.mockRejectedValue(new Error('disk full'));
    const host = await render(<TrashSettings />);
    await act(async () => button(host, 'Restore').click());
    await act(async () => vi.waitFor(() => expect(toastError).toHaveBeenCalledWith('disk full', undefined)));
  });

  it('offers to load the trash again when it could not', async () => {
    api.getTrash.mockRejectedValueOnce(new Error('offline')).mockResolvedValue({ days: 14, files: [] });
    const host = await render(<TrashSettings />);
    expect(host.textContent).toContain('The trash could not be loaded: offline');
    await act(async () => button(host, 'Load it again').click());
    await act(async () => vi.waitFor(() => expect(host.textContent).toContain('The trash is empty.')));
  });
});

describe('TrashToggle', () => {
  it('turns the trash off and shows what the server kept', async () => {
    api.getTrashSettings.mockResolvedValue({ enabled: true, days: 30 });
    api.updateTrashSettings.mockResolvedValue({ enabled: false, days: 30 });
    const host = await render(<TrashToggle />);
    const toggle = host.querySelector<HTMLInputElement>('#extra-trash')!;
    await act(async () => vi.waitFor(() => expect(toggle.disabled).toBe(false)));
    expect(host.textContent).toContain('Keeps deleted files 30 days.');
    await act(async () => toggle.click());
    await act(async () => vi.waitFor(() => expect(toggle.checked).toBe(false)));
    expect(api.updateTrashSettings.mock.calls[0][0]).toBe(false);
  });

  it('stays disabled with a way to retry when the setting could not load', async () => {
    api.getTrashSettings.mockRejectedValue(new Error('offline'));
    const host = await render(<TrashToggle />);
    await act(async () => vi.waitFor(() => expect(host.querySelector('[role="alert"]')?.textContent).toContain('offline')));
    expect(host.querySelector<HTMLInputElement>('#extra-trash')!.disabled).toBe(true);
  });
});
