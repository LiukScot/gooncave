// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useCreateBooruSite, useDeleteBooruSite, useUpdateBooruSite } from './booru-sites';
import { useUpdateCredential } from './credentials';
import { useUpdateSourceSettings } from './sources';

import { api } from '@/api';
import { queryKeys } from '@/lib/query-keys';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.restoreAllMocks();
});

it('asks again when files are searched next after the targets, a site or the key change', async () => {
  for (const method of ['updateSourceSettings', 'updateCredential', 'createBooruSite', 'updateBooruSite', 'deleteBooruSite'] as const) {
    vi.spyOn(api, method).mockResolvedValue({} as never);
  }
  let changes: Record<string, () => Promise<unknown>> = {};
  function Probe() {
    const targets = useUpdateSourceSettings();
    const key = useUpdateCredential();
    const added = useCreateBooruSite();
    const edited = useUpdateBooruSite();
    const removed = useDeleteBooruSite();
    changes = {
      targets: () => targets.mutateAsync({ display: [], targets: ['E621'] }),
      key: () => key.mutateAsync({ provider: 'SAUCENAO', apiKey: 'fake-key' }),
      added: () => added.mutateAsync({} as never),
      edited: () => edited.mutateAsync({ id: 'site', payload: { enabled: false } }),
      removed: () => removed.mutateAsync({ id: 'site', downloaded: 'keep' })
    };
    return null;
  }
  const queryClient = new QueryClient();
  root = createRoot(document.createElement('div'));
  await act(async () => {
    root?.render(<QueryClientProvider client={queryClient}><Probe /></QueryClientProvider>);
  });
  // The status of a file in its Sources window, and the counts in Settings.
  const shown = [queryKeys.files.providers('file'), queryKeys.sources.list()];
  for (const [name, change] of Object.entries(changes)) {
    for (const queryKey of shown) queryClient.setQueryData(queryKey, {});
    await act(async () => { await change(); });
    expect(
      shown.map((queryKey) => queryClient.getQueryState(queryKey)?.isInvalidated),
      name
    ).toEqual([true, true]);
  }
});
