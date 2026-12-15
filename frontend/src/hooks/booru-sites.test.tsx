// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useSiteAccessCheck, useUpdateBooruSite } from './booru-sites';

import { api, type SiteAccess } from '@/api';
import { queryKeys } from '@/lib/query-keys';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.restoreAllMocks();
});

it('reads the site list again after a check, since the core keeps what the site answered', async () => {
  const answer = { read: { state: 'ok', message: null }, favorites: null, login: null } as SiteAccess;
  vi.spyOn(api, 'testBooruSite').mockResolvedValue(answer);
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(queryKeys.booruSites.list(), []);
  let check: ReturnType<typeof useSiteAccessCheck> | null = null;
  const Probe = () => {
    check = useSiteAccessCheck('s1');
    return null;
  };
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<QueryClientProvider client={queryClient}><Probe /></QueryClientProvider>));
  expect(api.testBooruSite).not.toHaveBeenCalled();
  await act(async () => {
    await check!.refetch();
  });
  expect(api.testBooruSite).toHaveBeenCalledWith('s1');
  expect(queryClient.getQueryState(queryKeys.booruSites.list())?.isInvalidated).toBe(true);
});

it('forgets the last check of a site once its credentials change, without asking the site', async () => {
  vi.spyOn(api, 'updateBooruSite').mockResolvedValue({} as never);
  vi.spyOn(api, 'testBooruSite');
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const checked = { read: { state: 'ok', message: null }, favorites: null, login: null } as SiteAccess;
  let update: ReturnType<typeof useUpdateBooruSite> | null = null;
  const Probe = () => {
    useSiteAccessCheck('s1');
    update = useUpdateBooruSite();
    return null;
  };
  root = createRoot(document.createElement('div'));
  await act(async () => root?.render(<QueryClientProvider client={queryClient}><Probe /></QueryClientProvider>));
  queryClient.setQueryData(queryKeys.booruSites.access('s1'), checked);
  await act(async () => {
    await update!.mutateAsync({ id: 's1', payload: { name: 'Renamed' } });
  });
  expect(queryClient.getQueryData(queryKeys.booruSites.access('s1'))).toBe(checked);
  await act(async () => {
    await update!.mutateAsync({ id: 's1', payload: { apiKey: null } });
  });
  expect(queryClient.getQueryData(queryKeys.booruSites.access('s1'))).toBeUndefined();
  expect(api.testBooruSite).not.toHaveBeenCalled();
});
