// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useDuplicateGroups } from './useDuplicateGroups';

import { api } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let current: ReturnType<typeof useDuplicateGroups> | null = null;

function Probe(props: { userId?: string; onGallery: boolean; hasFiles: boolean }) {
  current = useDuplicateGroups(props.userId, props.onGallery, props.hasFiles);
  return null;
}

const render = async (props: { userId?: string; onGallery: boolean; hasFiles: boolean }) => {
  root ??= createRoot(document.createElement('div'));
  await act(async () => root?.render(<Probe {...props} />));
};

beforeEach(() => {
  vi.spyOn(api, 'startDuplicateScan').mockResolvedValue(undefined as never);
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.restoreAllMocks();
});

const status = (result: unknown, extra: object = {}) =>
  ({ status: 'done', result, ...extra }) as unknown as Awaited<ReturnType<typeof api.getDuplicateScanStatus>>;

it('waits for files on the gallery and for a core that matches duplicates', async () => {
  const get = vi.spyOn(api, 'getDuplicateScanStatus').mockResolvedValue(status(null));
  await render({ userId: undefined, onGallery: true, hasFiles: true });
  await render({ userId: 'u', onGallery: false, hasFiles: true });
  await render({ userId: 'u', onGallery: true, hasFiles: false });
  expect(get).not.toHaveBeenCalled();
  await render({ userId: 'u', onGallery: true, hasFiles: true });
  expect(get).toHaveBeenCalledTimes(1);
  expect(current?.groups).toEqual([]);
});

it('stacks the last result and says when the comparison limit cut it short', async () => {
  const groups = [{ id: 'g' }];
  vi.spyOn(api, 'getDuplicateScanStatus').mockResolvedValue(
    status({ groups, stats: { comparisons: 100_000 } })
  );
  await render({ userId: 'u', onGallery: true, hasFiles: true });
  expect(current?.groups).toEqual(groups);
  expect(current?.error).toContain('Comparison limit reached');
  await act(async () => current?.reset());
  expect(current?.groups).toEqual(groups);
});

it('shows why the status could not be read', async () => {
  vi.spyOn(api, 'getDuplicateScanStatus').mockRejectedValue(new Error('offline'));
  await render({ userId: 'u', onGallery: true, hasFiles: true });
  expect(current?.error).toBe('offline');
  expect(current?.groups).toBeNull();
});
