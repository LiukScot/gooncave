// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, createRef } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

const navigate = vi.hoisted(() => vi.fn());
vi.mock('@tanstack/react-router', async (importOriginal) => ({
  ...await importOriginal<typeof import('@tanstack/react-router')>(),
  Link: ({ to, children }: { to: string; children: React.ReactNode }) => <a href={to}>{children}</a>,
  useNavigate: () => navigate
}));

const masonryProps = vi.hoisted(() => vi.fn());
vi.mock('./VirtualGalleryMasonry', () => ({
  VirtualGalleryMasonry: (props: object) => {
    masonryProps(props);
    return <div data-testid="masonry" />;
  }
}));

import { GalleryView, type GalleryViewProps } from './GalleryView';

import { api, type FileItem } from '@/api';
import { ConfirmProvider } from '@/components/confirm-dialog';
import { DEFAULT_APPEARANCE, useAppearanceStore } from '@/stores/appearanceStore';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  useAppearanceStore.setState({ quickActions: DEFAULT_APPEARANCE.quickActions });
  masonryProps.mockReset();
  navigate.mockReset();
});

const renderGallery = (overrides: Partial<GalleryViewProps>) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const props: GalleryViewProps = {
    galleryFiles: [],
    duplicateGroups: [],
    duplicateScanError: null,
    sourceSites: [],
    galleryHasMore: false,
    galleryPageState: { loading: false, error: null },
    gallerySort: 'random',
    starsEnabled: false,
    maxGridColumns: 0,
    galleryFilters: { photos: true, videos: true, downloaded: false },
    galleryTagInput: '',
    galleryLoadMoreRef: createRef(),
    onTagInputChange: vi.fn(),
    onTagSearchNow: vi.fn(),
    onFilterChange: vi.fn(),
    onSortChange: vi.fn(),
    onFileOpen: vi.fn(),
    onGiveStar: vi.fn(),
    onStarFile: vi.fn(),
    onFileDeleted: vi.fn(),
    onLoadMore: vi.fn(),
    ...overrides
  };
  act(() =>
    root?.render(
      <QueryClientProvider client={new QueryClient()}>
        <ConfirmProvider>
          <GalleryView {...props} />
        </ConfirmProvider>
      </QueryClientProvider>
    )
  );
  return container;
};

const file: FileItem = {
  id: 'file-1',
  folderId: 'folder',
  path: '/library/1.jpg',
  locationType: 'LOCAL',
  sizeBytes: 1,
  mtime: '2026-01-01T00:00:00.000Z',
  sha256: 'hash',
  phash: null,
  mediaType: 'IMAGE',
  width: 100,
  height: 100,
  durationMs: null,
  thumbPath: null,
  thumbUrl: '/thumb.jpg',
  stars: 0,
  nextStarAt: null,
  createdAt: '2026-01-01T00:00:00.000Z',
  updatedAt: '2026-01-01T00:00:00.000Z'
};

it('renders files while duplicate groups are still being prepared', () => {
  const container = renderGallery({
    galleryFiles: [file],
    duplicateGroups: null
  });

  expect(container.querySelector('[data-testid="masonry"]')).not.toBeNull();
  expect(container.textContent).not.toContain('Finding duplicate groups');
  expect(masonryProps).toHaveBeenCalledWith(
    expect.objectContaining({ files: [file], duplicateGroups: undefined })
  );
});

// The panel renders outside the view, at the end of the page.
const openPanel = (container: HTMLElement) => {
  act(() => container.ownerDocument.querySelector<HTMLButtonElement>('.search-lens')!.click());
  return document.querySelector<HTMLElement>('.search-panel')!;
};

it('says Offline at once when the connection drops during a sync', () => {
  vi.stubGlobal('navigator', { ...navigator, onLine: false });
  const panel = openPanel(renderGallery({
    favoritesSync: { running: true, error: null, onSync: vi.fn() }
  }));
  vi.unstubAllGlobals();
  const sync = panel.querySelector('.panel-pills button');
  expect(sync?.textContent).toBe('Offline');
  expect(sync?.querySelector('.animate-spin')).toBeNull();
});

it('says why nothing shows with photos and videos off, and turns them back on', () => {
  const onFilterChange = vi.fn();
  const container = renderGallery({ galleryFilters: { photos: false, videos: false, downloaded: false }, onFilterChange });
  expect(container.querySelector('.gallery-empty')?.textContent).toContain('Photos and Videos are both off');
  act(() => container.querySelector<HTMLButtonElement>('.gallery-empty button')!.click());
  expect(onFilterChange).toHaveBeenCalledWith({ photos: true, videos: true });
});

it('shows random order without any read filter', () => {
  const container = renderGallery({ galleryFiles: [file], galleryHasMore: true });
  expect(container.textContent).not.toContain('Unread only');
  expect(container.textContent).not.toContain('Mark as read');
  expect(container.textContent).toContain('Load more');
});

it('offers account setup and import when the library is empty', () => {
  const onAddFromPhotos = vi.fn();
  const container = renderGallery({ onAddFiles: vi.fn(), onAddFromPhotos });
  const welcome = container.querySelector('.gallery-empty')!;
  expect(welcome.querySelector('a[href="/app/settings/accounts"]')?.textContent).toBe('Connect an account');
  act(() => button('Add files', welcome).click());
  expect(onAddFromPhotos).toHaveBeenCalledOnce();
  expect(container.textContent).not.toContain('Upload files');
  expect(container.textContent).not.toContain('Library:');
});

it('moves the action not chosen as the quick button into the panel', () => {
  useAppearanceStore.setState({
    quickActions: { ...DEFAULT_APPEARANCE.quickActions, gallery: 'sync' }
  });
  renderGallery({
    onAddFiles: vi.fn(),
    favoritesSync: { running: false, error: null, onSync: vi.fn() }
  });
  expect(document.querySelector('.search-lens-action')?.getAttribute('aria-label')).toBe('Sync favorites');
  act(() => document.querySelector<HTMLButtonElement>('.search-lens')?.click());
  expect([...document.querySelectorAll('.search-panel .panel-pills .panel-pill')].map((pill) => pill.textContent))
    .toEqual(['Add files']);
});

it('links the library to the file manager only where the app can open it', () => {
  expect(openPanel(renderGallery({})).querySelector('a')).toBeNull();
  act(() => root?.unmount());
  const panel = openPanel(renderGallery({ openFolderRoot: '/home/me/My Library#1' }));
  expect(panel.querySelector('a')?.getAttribute('href')).toBe('/open-folder?path=%2Fhome%2Fme%2FMy%20Library%231');
});

it('hands the files picked with "Add files" to the library, and lets the same ones be picked again', () => {
  renderGallery({});
  expect(document.querySelector('input[type="file"]')).toBeNull();
  act(() => root?.unmount());
  const onAddFiles = vi.fn();
  renderGallery({ onAddFiles });
  const input = document.querySelector<HTMLInputElement>('input[type="file"]')!;
  const photo = new File(['x'], 'cat.jpg', { type: 'image/jpeg' });
  Object.defineProperty(input, 'files', { value: [photo], configurable: true });
  act(() => { input.dispatchEvent(new Event('change', { bubbles: true })); });
  expect(onAddFiles).toHaveBeenCalledWith([photo]);
  expect(document.querySelector('.search-lens-action[aria-label="Add files"]')).not.toBeNull();
});

const bar = () => document.querySelector('[data-test-id="selection-bar"]');
const button = (name: string, within: ParentNode = document) =>
  [...within.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent?.trim() === name)!;

/** Ctrl-clicks the tile of `item`, which starts a selection. */
const select = (item: FileItem) => {
  const tile = document.createElement('div');
  tile.dataset.selectKey = item.id;
  const { gridProps } = masonryProps.mock.lastCall![0] as {
    gridProps: { onClickCapture: (event: object) => void };
  };
  act(() => gridProps.onClickCapture({
    target: tile, ctrlKey: true, metaKey: false, shiftKey: false,
    preventDefault: vi.fn(), stopPropagation: vi.fn()
  }));
};

it('keeps the selection when the tag dialog is cancelled', async () => {
  renderGallery({ galleryFiles: [file] });
  select(file);
  expect(bar()?.textContent).toContain('1 selected');
  act(() => button('Add tag').click());
  const dialog = document.querySelector('[role="dialog"]')!;
  await act(async () => [...dialog.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent === 'Cancel')!.click());
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(bar()?.textContent).toContain('1 selected');
});

const second: FileItem = { ...file, id: 'file-2', sha256: 'hash-2' };

const typeTags = (value: string) => {
  const input = document.querySelector<HTMLInputElement>('#selection-tag-input')!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
};

it('adds the typed tags to every selected file and ends the selection', async () => {
  const add = vi.spyOn(api, 'addManualTag').mockResolvedValue(undefined as never);
  renderGallery({ galleryFiles: [file, second] });
  select(file);
  act(() => button('Select all', bar()!).click());
  expect(bar()?.textContent).toContain('2 selected');
  act(() => button('Add tag').click());
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain('Add tags to 2 files');
  typeTags('cat dog');
  await act(async () => button('Add', document.querySelector('[role="dialog"]')!).click());
  expect(add.mock.calls).toEqual([
    ['file-1', 'cat', 'general'], ['file-1', 'dog', 'general'],
    ['file-2', 'cat', 'general'], ['file-2', 'dog', 'general']
  ]);
  expect(bar()).toBeNull();
  add.mockRestore();
});

it('removes the typed tags from the selected files', async () => {
  const suppress = vi.spyOn(api, 'suppressFileTags').mockResolvedValue(undefined as never);
  renderGallery({ galleryFiles: [file] });
  select(file);
  act(() => button('Remove tag').click());
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain('Remove tags from 1 files');
  typeTags('cat');
  await act(async () => button('Remove', document.querySelector('[role="dialog"]')!).click());
  expect(suppress).toHaveBeenCalledWith('file-1', ['cat']);
  suppress.mockRestore();
});

it('stars the selected files only when stars are on', async () => {
  renderGallery({ galleryFiles: [file] });
  select(file);
  expect(button('Give a star')).toBeUndefined();
  act(() => root?.unmount());
  const onStarFile = vi.fn().mockResolvedValue(undefined);
  renderGallery({ galleryFiles: [file], starsEnabled: true, onStarFile });
  select(file);
  await act(async () => button('Give a star').click());
  expect(onStarFile).toHaveBeenCalledWith('file-1');
});

it('deletes the selected files only after the person confirms', async () => {
  const remove = vi.spyOn(api, 'deleteFile').mockResolvedValue({ errors: [] } as never);
  const onFileDeleted = vi.fn();
  renderGallery({ galleryFiles: [file], onFileDeleted });
  select(file);
  await act(async () => button('Delete', bar()!).click());
  const dialog = () => document.querySelector('[role="alertdialog"], [role="dialog"]')!;
  expect(dialog().textContent).toContain('Delete 1 file from every device?');
  await act(async () => button('Cancel', dialog()).click());
  expect(remove).not.toHaveBeenCalled();
  expect(bar()?.textContent).toContain('1 selected');

  await act(async () => button('Delete', bar()!).click());
  await act(async () => button('Delete', dialog()).click());
  expect(remove).toHaveBeenCalledWith('file-1');
  expect(onFileDeleted).toHaveBeenCalledWith('file-1');
  remove.mockRestore();
});

it('keeps a file whose delete reports errors', async () => {
  const remove = vi.spyOn(api, 'deleteFile').mockResolvedValue({ errors: ['locked'] } as never);
  const onFileDeleted = vi.fn();
  renderGallery({ galleryFiles: [file], onFileDeleted });
  select(file);
  await act(async () => button('Delete', bar()!).click());
  await act(async () => button('Delete', document.querySelector('[role="alertdialog"], [role="dialog"]')!).click());
  expect(onFileDeleted).not.toHaveBeenCalled();
  remove.mockRestore();
});

it('shows a chip for each narrowing filter, and clearing them restores the whole gallery', () => {
  const onTagSearchNow = vi.fn();
  const onFilterChange = vi.fn();
  const onSortChange = vi.fn();
  const container = renderGallery({
    galleryTagInput: 'cat',
    galleryFilters: { photos: true, videos: false, downloaded: true },
    gallerySort: 'rated',
    onTagSearchNow, onFilterChange, onSortChange
  });
  const chips = [...container.querySelectorAll('.active-filter')].map((chip) => chip.textContent);
  expect(chips.join(' | ')).toContain('Photos only');
  expect(chips.join(' | ')).toContain('Downloaded only');
  act(() => button('Clear filters', container.querySelector('.gallery-empty')!).click());
  expect(onFilterChange).toHaveBeenCalledWith({ photos: true, videos: true });
  expect(onFilterChange).toHaveBeenCalledWith({ downloaded: false });
  expect(onTagSearchNow).toHaveBeenCalled();
  expect(onSortChange).not.toHaveBeenCalled();
});

it('names the media filter after the kind left on', () => {
  const container = renderGallery({ galleryFilters: { photos: false, videos: true, downloaded: false } });
  expect(container.textContent).toContain('Videos only');
});

it('turns photos, videos and downloaded on and off from the panel', () => {
  const onFilterChange = vi.fn();
  const panel = openPanel(renderGallery({ onFilterChange }));
  for (const name of ['Photos', 'Videos', 'Downloaded']) act(() => button(name, panel).click());
  expect(onFilterChange.mock.calls).toEqual([[{ photos: false }], [{ videos: false }], [{ downloaded: true }]]);
});

it('opens the picker from the panel and closes the panel', () => {
  useAppearanceStore.setState({
    quickActions: { ...DEFAULT_APPEARANCE.quickActions, gallery: 'sync' }
  });
  const onAddFromPhotos = vi.fn();
  const panel = openPanel(renderGallery({ onAddFiles: vi.fn(), onAddFromPhotos }));
  act(() => button('Add files', panel).click());
  expect(onAddFromPhotos).toHaveBeenCalledTimes(1);
  expect(document.querySelector('.search-panel')).toBeNull();
});

it('keeps setup out of a loading library and a library with files', () => {
  expect(renderGallery({ galleryPageState: { loading: true, error: null } }).textContent).not.toContain('Connect an account');
  act(() => root?.unmount());
  expect(renderGallery({ galleryFiles: [file] }).textContent).not.toContain('Connect an account');
});
