// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { TagPills } from './DetailSections';
import {
  deleteFileConfirmation,
  useFileDetailController,
  type FileDetailControllerOutput
} from './useFileDetailController';

import type { FileItem } from '@/api';
import { ConfirmProvider } from '@/components/confirm-dialog';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const waitFor = async (predicate: () => boolean) => {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    if (predicate()) return;
    await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
  }
  throw new Error('Condition was not met');
};

const buttonLabelled = (label: string) =>
  Array.from(document.querySelectorAll('button')).find(
    (button) => button.textContent === label
  );

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
});

it('describes only the remote favorites affected by a local delete', () => {
  const sites = [
    {
      id: 'e621-id',
      name: 'e621',
      presetKey: 'E621',
      siteReverseSyncEnabled: true
    },
    {
      id: 'danbooru-id',
      name: 'Danbooru',
      presetKey: 'DANBOORU',
      siteReverseSyncEnabled: false
    },
    {
      id: 'custom-id',
      name: 'Custom site',
      presetKey: null,
      siteReverseSyncEnabled: true
    }
  ];

  expect(deleteFileConfirmation(['E621', 'DANBOORU'], sites)).toBe(
    'This will delete the file from every device and remove the matching post from your favorites on e621.'
  );
  expect(deleteFileConfirmation(['E621', 'custom-id'], sites)).toBe(
    'This will delete the file from every device and remove the matching posts from your favorites on e621 and Custom site.'
  );
  expect(deleteFileConfirmation(['DANBOORU'], sites)).toBe(
    'This will delete the file from every device.'
  );
  expect(deleteFileConfirmation(['E621', 'DANBOORU'], sites, true, 14)).toBe(
    'This will move the file to the trash on every device. After 14 days it is deleted for good and the matching post is removed from your favorites on e621.'
  );
  expect(deleteFileConfirmation(['DANBOORU'], sites, true, 14)).toBe(
    'This will move the file to the trash on every device. After 14 days it is deleted for good.'
  );
  expect(deleteFileConfirmation(['E621'], [], false)).toBe(
    'This will delete the file from every device. Matching posts may also be removed from your remote favorites because site settings could not be verified.'
  );
});

it('subscribes to and blacklists a tag picked from a gallery tag pill', async () => {
  const subscribed: string[] = [];
  let blacklisted: string[] = ['gore'];
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith('/settings/blacklist')) {
      if (init?.method === 'PUT') {
        blacklisted = (JSON.parse(String(init.body)) as { tags: string[] }).tags;
      }
      return Response.json({ tags: blacklisted, applyToExplore: true, applyToGallery: false });
    }
    if (url.endsWith('/settings/subscriptions/tags') && init?.method === 'POST') {
      subscribed.push((JSON.parse(String(init.body)) as { tag: string }).tag);
      return Response.json({ tags: subscribed, artists: [] });
    }
    if (url.endsWith('/settings/subscriptions/tags')) {
      return Response.json({ tags: subscribed, artists: [] });
    }
    return Response.json({ sites: [] });
  });
  vi.stubGlobal('fetch', fetchMock);

  let ctl: FileDetailControllerOutput | null = null;
  function Harness() {
    ctl = useFileDetailController({
      gallery: { files: [], currentIndex: -1, goRelative: () => {} },
      sourceSettings: { display: [], targets: [] },
      mediaFullscreen: false,
      onFullscreenChange: () => {},
      onClose: () => {},
      onFileDeleted: () => {},
      onDeleteSent: () => {},
      onFileRestored: () => {}
    });
    return (
      <TagPills
        groups={[{
          category: 'general',
          tags: [{
            tag: 'red_fox_(character)',
            originals: ['red_fox_(character)'],
            category: 'general',
            sources: new Set<string>(),
            score: null
          }]
        }]}
        sourceSummary="none"
        onSelectTag={ctl.panelProps.onSelectTag}
      />
    );
  }

  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } }
  });
  act(() =>
    root!.render(
      <QueryClientProvider client={queryClient}>
        <ConfirmProvider>
          <Harness />
        </ConfirmProvider>
      </QueryClientProvider>
    )
  );

  act(() => ctl!.panelProps.onSelectTag('red_fox_(character)', 'general'));
  await waitFor(() => Boolean(buttonLabelled('Subscribe')));
  act(() => buttonLabelled('Subscribe')!.click());

  await waitFor(() => subscribed.length > 0);
  expect(subscribed).toEqual(['red_fox_(character)']);

  act(() => ctl!.panelProps.onSelectTag('red_fox_(character)', 'general'));
  await waitFor(() => Boolean(buttonLabelled('Add to blacklist')));
  expect(buttonLabelled('Add to blacklist')?.dataset.variant).toBe('destructive');
  expect(document.querySelector('[aria-label="Blacklisted"]')).toBeNull();
  act(() => buttonLabelled('Add to blacklist')!.click());
  await waitFor(() => blacklisted.length > 1);
  expect(blacklisted).toEqual(['gore', 'red_fox_(character)']);
  await waitFor(() => Boolean(document.querySelector('[aria-label="Blacklisted"]')));
});

it('subscribes to a tag picked from an artist pill as an artist', async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).endsWith('/settings/subscriptions/tags') && init?.method === 'POST') {
        bodies.push(JSON.parse(String(init.body)));
        return Response.json({ tags: [], artists: ['nawka'] });
      }
      if (String(input).endsWith('/settings/subscriptions/tags')) {
        return Response.json({ tags: [], artists: [] });
      }
      if (String(input).endsWith('/settings/blacklist')) {
        return Response.json({ tags: [], applyToExplore: true, applyToGallery: false });
      }
      return Response.json({ sites: [] });
    })
  );
  let ctl: FileDetailControllerOutput | null = null;
  function Harness() {
    ctl = useFileDetailController({
      gallery: { files: [], currentIndex: -1, goRelative: () => {} },
      sourceSettings: { display: [], targets: [] },
      mediaFullscreen: false,
      onFullscreenChange: () => {},
      onClose: () => {},
      onFileDeleted: () => {},
      onDeleteSent: () => {},
      onFileRestored: () => {}
    });
    return null;
  }
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() =>
    root!.render(
      <QueryClientProvider client={queryClient}>
        <ConfirmProvider>
          <Harness />
        </ConfirmProvider>
      </QueryClientProvider>
    )
  );
  act(() => ctl!.panelProps.onSelectTag('nawka', 'artist'));
  await waitFor(() => Boolean(buttonLabelled('Subscribe')));
  act(() => buttonLabelled('Subscribe')!.click());
  await waitFor(() => bodies.length > 0);
  expect(bodies).toEqual([{ tag: 'nawka', artist: true }]);
});

it('says when the next automatic source search runs, or why it stopped', async () => {
  const hour = 60 * 60 * 1000;
  const run = (provider: string, hoursAgo: number, changes: Record<string, unknown> = {}) => {
    const at = new Date(Date.now() - hoursAgo * hour).toISOString();
    return {
      id: `${provider}-${hoursAgo}`,
      fileId: 'file',
      provider,
      status: 'COMPLETED',
      cachedHit: false,
      score: null,
      sourceUrl: null,
      thumbUrl: null,
      createdAt: at,
      completedAt: at,
      error: null,
      ...changes
    };
  };
  const found = { score: 99, sourceUrl: 'https://e621.net/posts/7' };
  let providers: unknown[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) =>
      String(input).includes('/providers')
        ? Response.json({ providers })
        : Response.json({ tags: [], implied: [], favoriteSources: [], favoriteSourceLinks: [], artists: [], sites: [] })
    )
  );
  let ctl: FileDetailControllerOutput | null = null;
  const sourceSettings = { display: [], targets: ['E621'] };
  function Harness() {
    ctl = useFileDetailController({
      gallery: { files: [], currentIndex: -1, goRelative: () => {} },
      sourceSettings,
      mediaFullscreen: false,
      onFullscreenChange: () => {},
      onClose: () => {},
      onFileDeleted: () => {},
      onDeleteSent: () => {},
      onFileRestored: () => {}
    });
    return null;
  }
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() =>
    root!.render(
      <QueryClientProvider client={queryClient}>
        <ConfirmProvider>
          <Harness />
        </ConfirmProvider>
      </QueryClientProvider>
    )
  );

  const cases: [unknown[], string][] = [
    [[run('SAUCENAO', 1, { status: 'RUNNING' })], 'running now'],
    [[run('SAUCENAO', 1, found)], 'stopped (target found)'],
    [[run('SAUCENAO', 1, { ...found, score: 1 })], 'pending (missing providers rotate every 10 min)'],
    [[run('SAUCENAO', 8 * 24), run('FLUFFLE', 9 * 24)], 'stopped (7-day window elapsed)'],
    [[run('FLUFFLE', 8 * 24), run('SAUCENAO', 1)], 'in 23h'],
    [[run('SAUCENAO', 30), run('SAUCENAO', 1), run('FLUFFLE', 2)], 'in 22h'],
    [[run('SAUCENAO', 25), run('FLUFFLE', 1)], 'due now']
  ];
  for (const [index, [runs, text]] of cases.entries()) {
    providers = runs;
    const file = { id: `file-${index}`, path: '/library/a.png', mediaType: 'IMAGE' } as unknown as FileItem;
    act(() => ctl!.openFile(file));
    await waitFor(() => ctl!.panelProps.nextAutoScanText === text);
  }
});

it.each([
  [200, ['hidden file', 'sent file']],
  [500, ['hidden file', 'restored file']]
])('tells the gallery how a delete answered with %i ended', async (status, expected) => {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) =>
      init?.method === 'DELETE'
        ? Response.json({ status: 'deleted' }, { status })
        : Response.json({ sites: [], tags: [], providers: [] })
    )
  );
  const file = { id: 'file', path: '/library/a.png', mediaType: 'IMAGE' } as unknown as FileItem;
  const gallery = { files: [file], currentIndex: 0, goRelative: () => {} };
  const sourceSettings = { display: [], targets: [] };
  const told: string[] = [];
  let ctl: FileDetailControllerOutput | null = null;
  function Harness() {
    ctl = useFileDetailController({
      gallery,
      sourceSettings,
      mediaFullscreen: false,
      onFullscreenChange: () => {},
      onClose: () => {},
      onFileDeleted: (id) => told.push(`hidden ${id}`),
      onDeleteSent: (id) => told.push(`sent ${id}`),
      onFileRestored: (id) => told.push(`restored ${id}`)
    });
    return null;
  }
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() =>
    root!.render(
      <QueryClientProvider client={queryClient}>
        <ConfirmProvider>
          <Harness />
        </ConfirmProvider>
      </QueryClientProvider>
    )
  );
  act(() => ctl!.panelProps.onDeleteFile('file'));
  await waitFor(() => Boolean(buttonLabelled('Delete')));
  act(() => buttonLabelled('Delete')!.click());
  await waitFor(() => told.length === 1);

  // Leaving sends the delete without waiting for its undo window to close.
  act(() => root!.unmount());
  root = null;
  await waitFor(() => told.length === 2);
  expect(told).toEqual(expected);
});
