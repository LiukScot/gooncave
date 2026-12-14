// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { deleteFileConfirmation } from './fileDetailText';
import { STAR_UNDO_WINDOW_MS } from './star';
import { TagPills } from './TagPills';
import {
  galleryNeighbours,
  useFileDetailController,
  useNavPeek,
  type FileDetailControllerOutput
} from './useFileDetailController';

import type { FileItem } from '@/api';
import { ConfirmProvider } from '@/components/confirm-dialog';
import { queryKeys } from '@/lib/query-keys';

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

const image = (id: string) =>
  ({ id, path: '/library/a.png', mediaType: 'IMAGE' }) as unknown as FileItem;

/** Renders the controller, on an empty gallery unless `overrides` says otherwise. */
const renderController = (overrides: Partial<Parameters<typeof useFileDetailController>[0]> = {}) => {
  let ctl: FileDetailControllerOutput | null = null;
  const gallery = { files: [], currentIndex: -1, goRelative: () => {} };
  const sourceSettings = { display: [], targets: ['E621'] };
  function Harness() {
    ctl = useFileDetailController({
      gallery,
      sourceSettings,
      mediaFullscreen: false,
      onFullscreenChange: () => {},
      onClose: () => {},
      onFileDeleted: () => {},
      onDeleteSent: () => {},
      onFileRestored: () => {},
      ...overrides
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
  return { queryClient, current: () => ctl! };
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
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

it('says when the core will search for the sources next, or why it will not', async () => {
  let nextSearch: unknown = null;
  // A match the window shows, which the core may not count as found.
  const at = new Date(Date.now() - 60 * 60 * 1000).toISOString();
  const providers = [
    {
      id: 'run',
      fileId: 'file',
      provider: 'FLUFFLE',
      status: 'COMPLETED',
      cachedHit: false,
      score: 99,
      sourceUrl: 'https://e621.net/posts/7',
      thumbUrl: null,
      createdAt: at,
      completedAt: at,
      error: null
    }
  ];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) =>
      String(input).includes('/providers')
        ? Response.json({ providers, nextSearch })
        : Response.json({ tags: [], implied: [], favoriteSources: [], favoriteSourceLinks: [], artists: [], sites: [] })
    )
  );
  const { queryClient, current } = renderController();

  const scheduled = (ms: number) => ({ state: 'scheduled', at: new Date(Date.now() + ms).toISOString() });
  const cases: [unknown, string][] = [
    [{ state: 'running' }, 'running now'],
    [scheduled(0), 'waiting to search'],
    [{ ...scheduled(0), ahead: 3 }, 'queued, 3 ahead'],
    [scheduled(23 * 60 * 60 * 1000), 'in 23h'],
    [{ state: 'found' }, 'stopped (target found)'],
    [{ state: 'off' }, 'off. Choose a Target in Settings → File sources'],
    [{ state: 'away' }, 'off until the original is on this device']
  ];
  for (const [index, [next, text]] of cases.entries()) {
    nextSearch = next;
    act(() => current().openFile(image(`file-${index}`)));
    await waitFor(() => current().panelProps.nextAutoScanText === text);
  }

  // The last file is away. Its original arrives, then the targets change in Settings.
  nextSearch = scheduled(0);
  act(() => current().panelProps.onFileKept(`file-${cases.length - 1}`, 'LOCAL'));
  await waitFor(() => current().panelProps.nextAutoScanText === 'waiting to search');
  nextSearch = { state: 'off' };
  await act(() => queryClient.invalidateQueries({ queryKey: queryKeys.files.all }));
  await waitFor(() => current().panelProps.nextAutoScanText === 'off. Choose a Target in Settings → File sources');

  // A tag refresh can find a Target.
  nextSearch = { state: 'found' };
  act(() => current().panelProps.onRefreshTags());
  await waitFor(() => current().panelProps.nextAutoScanText === 'stopped (target found)');
});

it('counts down to the next search while the file stays open', async () => {
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] });
  const at = new Date(Date.now() + 2 * 60 * 60 * 1000).toISOString();
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) =>
      String(input).includes('/providers')
        ? Response.json({ providers: [], nextSearch: { state: 'scheduled', at } })
        : Response.json({ tags: [], implied: [], artists: [], sites: [] })
    )
  );
  const { current } = renderController();
  act(() => current().openFile(image('file')));
  await waitFor(() => current().panelProps.nextAutoScanText === 'in 2h');
  act(() => vi.advanceTimersByTime(60 * 60 * 1000));
  expect(current().panelProps.nextAutoScanText).toBe('in 1h');
});

it("asks for a queued file's place only with Debug info on", async () => {
  const asked: string[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/providers')) {
        asked.push(url);
        return Response.json({ providers: [], nextSearch: { state: 'scheduled', at: new Date().toISOString(), ahead: 2 } });
      }
      if (url.includes('/settings/extra')) return Response.json({ debugInfo: true });
      return Response.json({ tags: [], implied: [], favoriteSources: [], favoriteSourceLinks: [], artists: [], sites: [] });
    })
  );
  const { current } = renderController();
  act(() => current().openFile(image('file')));
  await waitFor(() => current().panelProps.nextAutoScanText === 'queued, 2 ahead');
  expect(asked.at(-1)).toContain('?ahead=true');
  expect(asked.filter((url) => !url.includes('ahead=true')).every((url) => url.endsWith('/providers'))).toBe(true);
});

it('does not say a file was never searched before the core answers, or when it fails', async () => {
  let answer: (response: Response) => void = () => {};
  vi.stubGlobal(
    'fetch',
    vi.fn((input: RequestInfo | URL) =>
      String(input).includes('/providers')
        ? new Promise<Response>((resolve) => { answer = resolve; })
        : Promise.resolve(Response.json({ tags: [], implied: [], artists: [], sites: [] }))
    )
  );
  const { queryClient, current } = renderController();
  act(() => current().openFile(image('file')));
  await waitFor(() => queryClient.isFetching({ queryKey: queryKeys.files.providers('file') }) === 1);
  expect(current().panelProps.providerMeta).toBeNull();
  answer(Response.json({ error: 'damaged' }, { status: 500 }));
  await waitFor(() => queryClient.getQueryState([...queryKeys.files.providers('file'), false])?.status === 'error');
  expect(current().panelProps.providerMeta).toBeNull();
});

it('keeps late answers about one file off the file opened after it', async () => {
  const tags = (tag: string) => ({
    tags: [{ tag, canonicalTag: tag, category: 'general', source: 'MANUAL', score: null, sourceUrl: null }],
    implied: [], favoriteSources: [], favoriteSourceLinks: []
  });
  const late = new Map<string, (response: Response) => void>();
  const held = (name: string) => new Promise<Response>((resolve) => late.set(name, resolve));
  let firstFails = false;
  vi.stubGlobal(
    'fetch',
    vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (init?.method === 'POST' && url.includes('/files/first/')) {
        return held(url.slice(url.lastIndexOf('/') + 1));
      }
      if (url.endsWith('/files/first/tags') && firstFails) return held('tags');
      if (url.endsWith('/tags')) return Promise.resolve(Response.json(tags(url.includes('/first/') ? 'first_tag' : 'second_tag')));
      if (url.includes('/providers')) return Promise.resolve(Response.json({ providers: [], nextSearch: null }));
      return Promise.resolve(Response.json({ artists: [], sites: [] }));
    })
  );
  const { queryClient, current } = renderController();
  const shown = () => current().panelProps.tagGroups.flatMap((group) => group.tags.map((entry) => entry.tag));
  const show = async (id: string) => {
    act(() => current().openFile(image(id)));
    await waitFor(() => shown()[0] === `${id}_tag`);
  };
  const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 20)));

  // A scan and a tag refresh of the first file end while the second one is open.
  await show('first');
  act(() => {
    current().panelProps.onRunAllProviders();
    current().panelProps.onRefreshTags();
  });
  await waitFor(() => late.size === 3);
  expect(current().panelProps.providerState.loading).toBe(true);
  await show('second');
  expect(current().panelProps.providerState.loading).toBe(false);
  late.get('saucenao')!(Response.json({ error: 'The scan failed.' }, { status: 500 }));
  late.get('fluffle')!(Response.json({ providerRun: null }));
  late.get('refresh')!(Response.json({ job: { id: 'job', fileId: 'first', status: 'done', error: null } }));
  await settle();
  expect(shown()).toEqual(['second_tag']);
  expect(current().panelProps.providerState).toMatchObject({ loading: false, error: null });
  await show('first');
  expect(current().panelProps.providerState.error).toContain('The scan failed.');
  // A refresh that ended meanwhile says so once.
  expect(current().panelProps.tagRefreshStatus).toBe('done');
  await show('second');
  await show('first');
  expect(current().panelProps.tagRefreshStatus).toBeNull();

  // The first file's tags fail to load while the second one is open.
  firstFails = true;
  act(() => current().openFile(image('second')));
  queryClient.removeQueries({ queryKey: queryKeys.files.tags('first') });
  late.clear();
  act(() => current().openFile(image('first')));
  await waitFor(() => late.has('tags'));
  await show('second');
  late.get('tags')!(Response.json({ error: 'damaged' }, { status: 500 }));
  await settle();
  expect(shown()).toEqual(['second_tag']);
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

/** Answers star requests with `status` and records which files got one. */
const stubStars = (status: number) => {
  const starred: string[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (init?.method === 'POST' && url.endsWith('/star')) {
        starred.push(url.split('/').at(-2)!);
        return status === 200
          ? Response.json({ stars: 7, nextStarAt: '2100-01-01T00:00:00.000Z' })
          : Response.json({ error: 'Too early' }, { status });
      }
      return Response.json({ sites: [], tags: [], providers: [] });
    })
  );
  return starred;
};

const starrable = (id: string): FileItem => ({ ...image(id), stars: 2, nextStarAt: null });

it('never sends a star that was undone', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  const starred = stubStars(200);
  const { current } = renderController();
  act(() => current().openFile(starrable('first')));
  act(() => current().panelProps.onGiveStar());
  expect(current().panelProps.selectedFile.stars).toBe(3);
  act(() => current().panelProps.onUndoStar());
  expect(current().panelProps.selectedFile).toMatchObject({ stars: 2, nextStarAt: null });
  await act(() => vi.advanceTimersByTimeAsync(STAR_UNDO_WINDOW_MS));
  // Leaving sends a waiting star, and its request starts a little later.
  act(() => root!.unmount());
  root = null;
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(starred).toEqual([]);
});

it('sends a waiting star to its own file when another one opens', async () => {
  const starred = stubStars(200);
  const { current } = renderController();
  act(() => current().openFile(starrable('first')));
  act(() => current().panelProps.onGiveStar());
  act(() => current().openFile(starrable('second')));
  await waitFor(() => starred.length === 1 && !current().panelProps.starState.loading);
  expect(starred).toEqual(['first']);
  expect(current().panelProps.selectedFile).toMatchObject({ id: 'second', stars: 2, nextStarAt: null });
});

it('takes a star back when the server refuses it', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  const starred = stubStars(409);
  const { current } = renderController();
  act(() => current().openFile(starrable('first')));
  act(() => current().panelProps.onGiveStar());
  await act(() => vi.advanceTimersByTimeAsync(STAR_UNDO_WINDOW_MS));
  vi.useRealTimers();
  await waitFor(() => current().panelProps.selectedFile.stars === 2);
  expect(starred).toEqual(['first']);
  expect(current().panelProps.selectedFile.nextStarAt).toBeNull();
});

it('hands a file that arrived incomplete to the browser instead of sharing it', async () => {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) =>
      String(input).includes('/content')
        ? new Response('abc')
        : Response.json({ sites: [], tags: [], providers: [] })
    )
  );
  const share = vi.fn(async () => undefined);
  Object.assign(navigator, { share, canShare: () => true });
  const downloads: string[] = [];
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    downloads.push(this.href);
  });
  try {
    const { current } = renderController();
    act(() => current().openFile({ ...image('file'), sizeBytes: 10 }));
    act(() => current().panelProps.onDownloadFile());
    await waitFor(() => current().panelProps.shareState.error !== null);
    expect(current().panelProps.shareState).toEqual({
      loading: false,
      error: 'Incomplete download (3 of 10 bytes)'
    });
    expect(downloads).toEqual([expect.stringContaining('/files/file/content')]);
    expect(share).not.toHaveBeenCalled();
  } finally {
    click.mockRestore();
    Reflect.deleteProperty(navigator, 'share');
    Reflect.deleteProperty(navigator, 'canShare');
  }
});

it('finds the loaded files either side of the open one', () => {
  const files = ['a', 'b', 'c'].map((id) => ({ id }) as FileItem);
  expect(galleryNeighbours(files, 1)).toEqual({
    hasPrev: true,
    hasNext: true,
    prevLoadedFile: files[0],
    nextLoadedFile: files[2]
  });
  expect(galleryNeighbours(files, 0)).toMatchObject({ hasPrev: false, prevLoadedFile: null });
  expect(galleryNeighbours(files, 2)).toMatchObject({ hasNext: false, nextLoadedFile: null });
  expect(galleryNeighbours(files, -1)).toEqual({
    hasPrev: false,
    hasNext: false,
    prevLoadedFile: null,
    nextLoadedFile: null
  });
});

it('shows the arrows for a moment after each file opens', () => {
  vi.useFakeTimers();
  let peek = false;
  function Probe({ fileId }: { fileId: string | null }) {
    peek = useNavPeek(fileId);
    return null;
  }
  const peekRoot = createRoot(document.createElement('div'));
  act(() => peekRoot.render(<Probe fileId={null} />));
  expect(peek).toBe(false);
  act(() => peekRoot.render(<Probe fileId="a" />));
  expect(peek).toBe(true);
  act(() => vi.advanceTimersByTime(1200));
  expect(peek).toBe(false);
  act(() => peekRoot.render(<Probe fileId="b" />));
  expect(peek).toBe(true);
  act(() => peekRoot.render(<Probe fileId={null} />));
  expect(peek).toBe(false);
  act(() => peekRoot.unmount());
  vi.useRealTimers();
});

it('moves, toggles fullscreen and closes from the keys and the panel', () => {
  vi.stubGlobal('fetch', vi.fn(async () => Response.json({ sites: [], tags: [], providers: [] })));
  const goRelative = vi.fn();
  const onFullscreenChange = vi.fn();
  const onClose = vi.fn();
  const files = [image('a'), image('b')];
  const { current } = renderController({
    gallery: { files, currentIndex: 0, goRelative },
    onFullscreenChange,
    onClose
  });
  act(() => current().openFile(files[0]));
  const press = (key: string) => act(() => { window.dispatchEvent(new KeyboardEvent('keydown', { key })); });

  press('ArrowRight');
  press('ArrowLeft');
  act(() => current().panelProps.onGoRelative(1));
  expect(goRelative.mock.calls).toEqual([[1], [-1], [1]]);
  press('f');
  act(() => current().panelProps.onToggleFullscreen());
  expect(onFullscreenChange.mock.calls).toEqual([[true], [true]]);

  press('Escape');
  expect(onClose).toHaveBeenCalledOnce();
  expect(current().selectedFile).toBeNull();

  // A close that follows a navigation already under way leaves the route alone.
  act(() => current().openFile(files[1]));
  act(() => current().closeFile({ syncUrl: false }));
  expect(current().selectedFile).toBeNull();
  expect(onClose).toHaveBeenCalledOnce();
});

it('leaves fullscreen on Escape before it closes the file', () => {
  vi.stubGlobal('fetch', vi.fn(async () => Response.json({ sites: [], tags: [], providers: [] })));
  const onFullscreenChange = vi.fn();
  const onClose = vi.fn();
  const { current } = renderController({ mediaFullscreen: true, onFullscreenChange, onClose });
  act(() => current().openFile(image('a')));
  act(() => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); });
  expect(onFullscreenChange).toHaveBeenCalledWith(false);
  expect(onClose).not.toHaveBeenCalled();
  expect(current().selectedFile).not.toBeNull();
});
