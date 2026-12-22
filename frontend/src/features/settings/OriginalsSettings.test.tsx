// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { OriginalsSettings } from './OriginalsSettings';

const api = vi.hoisted(() => ({ getOriginals: vi.fn(), updateOriginals: vi.fn(), previewKeepAll: vi.fn() }));
const confirm = vi.hoisted(() => vi.fn());
const location = vi.hoisted(() => ({ hash: '' }));
vi.mock('@/api', () => ({ api }));
vi.mock('@/components/confirm-dialog', () => ({ useConfirm: () => confirm }));
vi.mock('sonner', () => ({ toast: { error: vi.fn() } }));
vi.mock('@tanstack/react-router', () => ({
  useLocation: ({ select }: { select: (value: typeof location) => unknown }) => select(location)
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  vi.clearAllMocks();
});

const render = async (hash: string, keepAll = false) => {
  location.hash = hash;
  api.getOriginals.mockResolvedValue({
    upload: false, keepAll, defaultKeepAll: false, folderConnected: false, localBytes: 0, status: {}
  });
  const host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => root?.render(<QueryClientProvider client={client}><OriginalsSettings /></QueryClientProvider>));
  const box = await vi.waitFor(() => {
    const found = host.querySelector<HTMLInputElement>('#originals-keep-all');
    expect(found).not.toBeNull();
    return found!;
  });
  return box;
};

it('brings Keep every file into view when a page links to it', async () => {
  const scroll = vi.fn();
  HTMLElement.prototype.scrollIntoView = scroll;
  const box = await render('originals-keep-all');
  expect(document.activeElement).toBe(box);
  expect(scroll).toHaveBeenCalledWith({ block: 'center' });
  expect(box.closest('.list-group-item')?.classList.contains('settings-row-asked')).toBe(true);
});

it('leaves the focus alone on an ordinary visit', async () => {
  const box = await render('');
  expect(document.activeElement).not.toBe(box);
  expect(box.closest('.list-group-item')?.classList.contains('settings-row-asked')).toBe(false);
});

it.each([
  [0, 'when you open them.'],
  [1, 'when you open them. 1 favorite stays here: its post is no longer on the site.'],
  [28, 'when you open them. 28 favorites stay here: their posts are no longer on the site.']
])('says that %i favorites without a post stay before freeing the others', async (count, end) => {
  const none = { files: 0, bytes: 0 };
  api.previewKeepAll.mockResolvedValue({ download: none, free: { files: 5, bytes: 10 }, staying: { files: count, bytes: 1 } });
  confirm.mockResolvedValue(false);
  const box = await render('', true);
  await act(async () => box.click());
  await vi.waitFor(() => expect(confirm).toHaveBeenCalled());
  expect(confirm.mock.calls[0][0].endsWith(end)).toBe(true);
  expect(api.updateOriginals).not.toHaveBeenCalled();
});
