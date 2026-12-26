// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useGalleryController, type GalleryControllerOutput } from './useGalleryController';

import type { DeviceProfile, FileItem } from '@/api';
import { useGalleryUiStore } from '@/stores/galleryUiStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const route = vi.hoisted(() => ({ pathname: '/app/gallery' }));
vi.mock('@tanstack/react-router', () => ({
  useLocation: ({ select }: { select: (location: { pathname: string }) => unknown }) => select(route),
  useNavigate: () => async () => undefined,
  useRouter: () => ({})
}));

let root: ReturnType<typeof createRoot> | null = null;
let ctl: GalleryControllerOutput;
/** What the answers to the file requests wait for. */
let answered: Promise<void>;

/** Opens the gallery, newest first, over the files `list` gives for each order. */
const open = (list: (sort: string | null) => string[]) => {
  answered = Promise.resolve();
  vi.stubGlobal(
    'fetch',
    vi.fn((input: RequestInfo | URL) => {
      const url = new URL(String(input), 'http://localhost');
      if (url.pathname.endsWith('/files')) {
        const ids = list(url.searchParams.get('sort'));
        const offset = Number(url.searchParams.get('offset'));
        const page = ids.slice(offset, offset + Number(url.searchParams.get('limit')));
        return answered.then(() =>
          Response.json({ files: page.map((id) => ({ id, stars: 0 })), total: ids.length })
        );
      }
      if (url.pathname.endsWith('/settings/blacklist')) {
        return Promise.resolve(Response.json({ tags: [], applyToExplore: false, applyToGallery: false }));
      }
      return Promise.resolve(Response.json({ sites: [] }));
    })
  );
  const user = { id: 'user', capabilities: { duplicates: false } } as unknown as DeviceProfile;
  function Harness() {
    ctl = useGalleryController({ authUser: user });
    return null;
  }
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() => {
    useGalleryUiStore.setState({ gallerySort: 'mtime_desc' });
    root!.render(
      <QueryClientProvider client={client}>
        <Harness />
      </QueryClientProvider>
    );
  });
};

it('waits for the first list before treating the library as empty', async () => {
  open(() => ['one']);
  expect(ctl.viewProps.galleryPageState.loading).toBe(true);
  await shows('one');
  expect(ctl.viewProps.galleryPageState.loading).toBe(false);
});

const ids = () => ctl.galleryFiles.map((file) => file.id);
const shows = (expected: string) =>
  vi.waitFor(async () => {
    await act(async () => {});
    expect(ids().join()).toBe(expected);
  });

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  route.pathname = '/app/gallery';
  useGalleryUiStore.setState(useGalleryUiStore.getInitialState());
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
});

it('keeps changed, deleted and restored files when coming back to an order', async () => {
  open((sort) => (sort === 'mtime_asc' ? ['old'] : ['a', 'b', 'c']));
  await shows('a,b,c');
  act(() => ctl.updateFile('a', { stars: 1 } as Partial<FileItem>));
  act(() => ctl.removeFileFromGallery('b'));
  act(() => ctl.removeFileFromGallery('c'));
  act(() => ctl.restoreFileToGallery('b'));

  act(() => ctl.viewProps.onSortChange('mtime_asc'));
  await shows('old');

  // Nothing answers from here, so the list can only come from what was kept.
  answered = new Promise(() => {});
  act(() => ctl.viewProps.onSortChange('mtime_desc'));
  await shows('a,b');
  expect(ctl.galleryFiles[0].stars).toBe(1);
  expect(ctl.galleryCountText).toBe('2');
});

it('shows a change made in another order when coming back to one', async () => {
  open((sort) => (sort === 'mtime_asc' ? ['c', 'b', 'a'] : ['a', 'b', 'c']));
  await shows('a,b,c');
  act(() => ctl.viewProps.onSortChange('mtime_asc'));
  await shows('c,b,a');
  act(() => ctl.updateFile('a', { stars: 1 } as Partial<FileItem>));
  act(() => ctl.removeFileFromGallery('b'));
  act(() => ctl.removeFileFromGallery('c'));
  act(() => ctl.restoreFileToGallery('c'));

  answered = new Promise(() => {});
  act(() => ctl.viewProps.onSortChange('mtime_desc'));
  await shows('a,c');
  expect(ctl.galleryFiles[0].stars).toBe(1);
  expect(ctl.galleryCountText).toBe('2');
});

it('shows a deleted file again once it is restored from the trash', async () => {
  let onServer = ['a', 'b'];
  open(() => onServer);
  await shows('a,b');
  act(() => ctl.viewProps.onFileDeleted('b'));
  onServer = ['a'];
  await act(async () => ctl.reloadGallery());
  await shows('a');

  onServer = ['a', 'b'];
  await act(async () => ctl.reloadGallery());
  await shows('a,b');
});

it('loads every file once while a deleted one can still be restored', async () => {
  let onServer = Array.from({ length: 450 }, (_, index) => `f${index}`);
  open(() => onServer);
  const left = onServer.filter((id) => id !== 'f5');
  await shows(onServer.slice(0, 200).join());
  act(() => ctl.removeFileFromGallery('f5'));

  // The server still lists it until the delete is sent.
  await act(async () => ctl.viewProps.onLoadMore());
  await shows(left.slice(0, 398).join());
  expect(ctl.galleryCountText).toBe('449');

  onServer = left;
  await act(async () => ctl.viewProps.onLoadMore());
  await shows(left.join());
  expect(ctl.galleryHasMore).toBe(false);
});

it('stops at the end of the list while a deleted file can still be restored', async () => {
  const onServer = Array.from({ length: 250 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  act(() => ctl.removeFileFromGallery('f5'));
  await act(async () => ctl.viewProps.onLoadMore());
  await act(async () => ctl.viewProps.onLoadMore());
  await shows(onServer.filter((id) => id !== 'f5').join());
  expect(ctl.galleryHasMore).toBe(false);
});

it('counts a file once when it is restored after loading more', async () => {
  const onServer = Array.from({ length: 450 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  act(() => ctl.removeFileFromGallery('f5'));
  await act(async () => ctl.viewProps.onLoadMore());
  act(() => ctl.restoreFileToGallery('f5'));
  expect(ids()[5]).toBe('f5');
  expect(ctl.galleryCountText).toBe('450');
});

it('keeps a deletion and a star made while the next page loads', async () => {
  const onServer = Array.from({ length: 250 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  let answer = () => {};
  answered = new Promise((resolve) => {
    answer = resolve;
  });
  act(() => ctl.viewProps.onLoadMore());
  act(() => ctl.viewProps.onFileDeleted('f5'));
  act(() => ctl.updateFile('f0', { stars: 1 } as Partial<FileItem>));
  answer();
  await shows(onServer.filter((id) => id !== 'f5').join());
  expect(ctl.galleryCountText).toBe('249');
  expect(ctl.galleryFiles[0].stars).toBe(1);
});

it('puts a restored file in its place in the order on screen', async () => {
  open((sort) => (sort === 'mtime_asc' ? ['c', 'b', 'a'] : ['a', 'b', 'c']));
  await shows('a,b,c');
  // The Undo message keeps the function it was shown with.
  const undo = ctl.restoreFileToGallery;
  act(() => ctl.removeFileFromGallery('a'));
  act(() => ctl.viewProps.onSortChange('mtime_asc'));
  await shows('c,b');
  act(() => undo('a'));
  expect(ids().join()).toBe('c,b,a');
  expect(ctl.galleryCountText).toBe('3');
});

it('reaches the last file when the server deletes one before it answers', async () => {
  let onServer = Array.from({ length: 401 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  act(() => ctl.removeFileFromGallery('f5'));
  onServer = onServer.filter((id) => id !== 'f5');
  await act(async () => ctl.viewProps.onLoadMore());
  await shows(onServer.slice(0, 399).join());
  expect(ctl.galleryHasMore).toBe(true);

  act(() => ctl.markDeleteSent('f5'));
  await act(async () => ctl.viewProps.onLoadMore());
  await shows(onServer.join());
  expect(ctl.galleryCountText).toBe('400');
  expect(ctl.galleryHasMore).toBe(false);
});

it('keeps hiding a file deleted again after it was restored from the trash', async () => {
  open(() => ['a', 'b']);
  await shows('a,b');
  act(() => ctl.viewProps.onFileDeleted('b'));
  act(() => ctl.removeFileFromGallery('b'));
  await act(async () => ctl.reloadGallery());
  expect(ids().join()).toBe('a');
});

it('adds to the list on screen after a filter changed away from the gallery', async () => {
  const onServer = Array.from({ length: 450 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  route.pathname = '/app/explore';
  act(() =>
    useGalleryUiStore.setState(({ galleryFilters }) => ({
      galleryFilters: { ...galleryFilters, downloaded: true }
    }))
  );
  await act(async () => ctl.viewProps.onLoadMore());
  expect(ids().join()).toBe(onServer.slice(0, 400).join());
});

it('gives the file after the last loaded one as soon as its page loads', async () => {
  const onServer = Array.from({ length: 250 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  let next: unknown;
  await act(async () => {
    next = await ctl.goRelative('f199', 1);
  });
  expect(next).toMatchObject({ id: 'f200' });
});

it('shows nothing, without asking, when photos and videos are both off', async () => {
  const asked = vi.fn((): string[] => ['a']);
  open(asked);
  await shows('a');
  const before = asked.mock.calls.length;
  act(() => ctl.viewProps.onFilterChange({ photos: false, videos: false }));
  await shows('');
  expect(asked).toHaveBeenCalledTimes(before);
  expect(ctl.viewProps.galleryPageState).toEqual({ loading: false, error: null });
});

it('says why a page could not load', async () => {
  open(() => {
    throw new Error('The library is not reachable');
  });
  await vi.waitFor(async () => {
    await act(async () => {});
    expect(ctl.viewProps.galleryPageState).toEqual({ loading: false, error: 'The library is not reachable' });
  });
});

it('refreshes every loaded file in place, past the first page', async () => {
  const onServer = Array.from({ length: 250 }, (_, index) => `f${index}`);
  open(() => onServer);
  await shows(onServer.slice(0, 200).join());
  await act(async () => {
    await ctl.goRelative('f199', 1);
  });
  await shows(onServer.join());
  expect(ctl.selectedFileIndex('f200')).toBe(200);
  expect(ctl.selectedFileIndex('missing')).toBe(-1);

  await act(async () => {
    await ctl.refreshGallery(true);
  });
  await shows(onServer.join());
});

/** Answers the star request of each file with `answer`, and the rest as `open` does. */
const starAnswers = (answer: () => Promise<Response>) => {
  const listing = globalThis.fetch;
  vi.stubGlobal(
    'fetch',
    vi.fn((input: RequestInfo | URL, init?: RequestInit) =>
      String(input).endsWith('/star') ? answer() : listing(input, init)
    )
  );
};
const tile = (id: string) => ctl.galleryFiles.find((file) => file.id === id)!;

it('shows a star on the tile while the core is still writing it', async () => {
  open(() => ['a']);
  await shows('a');
  starAnswers(() => new Promise(() => {}));
  act(() => void ctl.viewProps.onGiveStar('a'));
  await vi.waitFor(() => expect(tile('a').stars).toBe(1));
  expect(tile('a').nextStarAt).not.toBeNull();
});

it('shows the star another device gave when the core refuses one', async () => {
  open(() => ['a']);
  await shows('a');
  const nextStarAt = '2030-01-01T00:00:00.000Z';
  starAnswers(() =>
    Promise.resolve(
      Response.json({ error: 'This file already got a star in the last 24 hours.', stars: 4, nextStarAt }, { status: 409 })
    )
  );
  await act(() => ctl.viewProps.onGiveStar('a'));
  expect(tile('a')).toMatchObject({ stars: 4, nextStarAt });
});

it('takes the star back when it could not be sent', async () => {
  open(() => ['a']);
  await shows('a');
  starAnswers(() => Promise.resolve(new Response('down', { status: 500 })));
  await act(() => ctl.viewProps.onGiveStar('a'));
  expect(tile('a')).toMatchObject({ stars: 0, nextStarAt: null });
});
