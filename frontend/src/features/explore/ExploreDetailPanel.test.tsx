// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, useLayoutEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

vi.mock('@/features/pools/PoolNavigators', () => ({
  PoolNavigators: () => null
}));

import { ExploreDetailPanel } from './ExploreDetailPanel';

import type { ExplorePost } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const post: ExplorePost = {
  remoteId: '123',
  previewUrl: 'https://t.furaffinity.net/123.jpg',
  sampleUrl: null,
  fileUrl: null,
  width: 100,
  height: 100,
  score: null,
  rating: null,
  md5: null,
  createdAt: null,
  tags: [],
  favCount: null,
  uploader: null,
  fileExt: 'png',
  fileSize: null,
  favorited: false,
  voted: null,
  siteId: 'fa',
  siteName: 'FurAffinity',
  engine: 'furaffinity',
  sourceUrl: 'https://www.furaffinity.net/view/123/',
  parentId: null,
  hasChildren: false,
  poolIds: []
};

const waitFor = async (predicate: () => boolean) => {
  const deadline = Date.now() + 1_000;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await act(async () => new Promise((resolve) => setTimeout(resolve, 10)));
  }
  throw new Error('Condition was not met');
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

it('renders the original Rule34 image and GIF in full view', async () => {
  const queryClient = new QueryClient();
  const container = document.createElement('div');
  root = createRoot(container);
  const renderPost = async (fileUrl: string, sampleUrl: string) => {
    await act(async () => {
      root?.render(
        <QueryClientProvider client={queryClient}>
          <ExploreDetailPanel
            post={{
              ...post,
              engine: 'gelbooru',
              siteName: 'rule34.xxx',
              sourceUrl: 'https://rule34.xxx/index.php?page=post&s=view&id=123',
              fileUrl,
              sampleUrl
            }}
            prevPost={null}
            nextPost={null}
            supportsVote={false}
            canVote={false}
            canFavorite={false}
            favorited={false}
            voted={null}
            voteBusy={false}
            favoriteBusy={false}
            backLabel="Back"
            hasPrev={false}
            hasNext={false}
            onGoRelative={vi.fn()}
            onClose={vi.fn()}
            onVote={vi.fn()}
            onFavorite={vi.fn()}
            onSelectTag={vi.fn()}
            onOpenRelated={vi.fn()}
          />
        </QueryClientProvider>
      );
    });
  };

  await renderPost('https://rule34.xxx/images/123.jpg', 'https://rule34.xxx/samples/123.jpg');
  expect(container.querySelector<HTMLImageElement>('.file-detail-media')?.src)
    .toBe('https://rule34.xxx/images/123.jpg');

  await renderPost('https://rule34.xxx/images/123.gif', 'https://rule34.xxx/samples/123.jpg');
  expect(container.querySelector<HTMLImageElement>('.file-detail-media')?.src)
    .toBe('https://rule34.xxx/images/123.gif');
});

it('copies the remote post link from the info row', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText }
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } }
  });
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={{ ...post, fileUrl: 'https://d.furaffinity.net/full.png' }}
          prevPost={null}
          nextPost={null}
          supportsVote={false}
          canVote={false}
          canFavorite={false}
          favorited={false}
          voted={null}
          voteBusy={false}
          favoriteBusy={false}
          backLabel="Back"
          hasPrev={false}
          hasNext={false}
          onGoRelative={vi.fn()}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });

  const copyButton = container.querySelector<HTMLButtonElement>(
    'button[aria-label="Copy post link"]'
  );
  if (!copyButton) throw new Error('Copy post link button was not rendered');
  await act(async () => copyButton.click());

  expect(writeText).toHaveBeenCalledWith(post.sourceUrl);
  expect(
    container.querySelector('button[aria-label="Post link copied"]')
  ).not.toBeNull();
});

it('shares the post link through the share sheet when there is one', async () => {
  const share = vi.fn().mockResolvedValue(undefined);
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'share', { configurable: true, value: share });
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText }
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } }
  });
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={post}
          prevPost={null}
          nextPost={null}
          supportsVote={false}
          canVote={false}
          canFavorite={false}
          favorited={false}
          voted={null}
          voteBusy={false}
          favoriteBusy={false}
          backLabel="Back"
          hasPrev={false}
          hasNext={false}
          onGoRelative={vi.fn()}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });

  await act(async () => document.body.querySelector<HTMLButtonElement>('button[aria-label="More actions"]')?.click());
  const shareButton = [...document.querySelectorAll<HTMLButtonElement>('.more-actions-menu button')]
    .find((button) => button.textContent === 'Share');
  if (!shareButton) throw new Error('Share button was not rendered');
  await act(async () => shareButton.click());

  expect(share).toHaveBeenCalledWith(
    expect.objectContaining({ url: post.sourceUrl })
  );
  expect(writeText).not.toHaveBeenCalled();
  Reflect.deleteProperty(navigator, 'share');
});

it('keeps an optimistic favorite visibly active while the request is pending', async () => {
  const queryClient = new QueryClient();
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={{ ...post, fileUrl: 'https://d.furaffinity.net/full.png' }}
          prevPost={null}
          nextPost={null}
          supportsVote={false}
          canVote={false}
          canFavorite
          favorited
          voted={null}
          voteBusy={false}
          favoriteBusy
          backLabel="Back"
          hasPrev={false}
          hasNext={false}
          onGoRelative={vi.fn()}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });

  const button = document.body.querySelector<HTMLButtonElement>(
    'button[aria-label="Unfavorite"]'
  );
  expect(button?.classList.contains('is-on')).toBe(true);
  expect(button?.disabled).toBe(false);
  expect(button?.getAttribute('aria-busy')).toBe('true');
});

it('keeps an optimistic automatic upvote selected while it is pending', async () => {
  const queryClient = new QueryClient();
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={{ ...post, fileUrl: 'https://d.furaffinity.net/full.png' }}
          prevPost={null}
          nextPost={null}
          supportsVote
          canVote
          canFavorite
          favorited
          voted={1}
          voteBusy
          favoriteBusy
          backLabel="Back"
          hasPrev={false}
          hasNext={false}
          onGoRelative={vi.fn()}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });

  await act(async () => document.body.querySelector<HTMLButtonElement>('button[aria-label="More actions"]')?.click());
  const upvote = document.querySelector<HTMLButtonElement>('.more-actions-menu button[aria-label="Vote up"]');
  expect(upvote?.disabled).toBe(true);
  expect(upvote?.getAttribute('aria-pressed')).toBe('true');
  expect(upvote?.classList.contains('is-on')).toBe(true);
});

it('shows a failed full-resolution lookup and retries it', async () => {
  const retryPost = {
    ...post,
    remoteId: 'retry-123',
    sourceUrl: 'https://www.furaffinity.net/view/retry-123/'
  };
  let detailAttempts = 0;
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes('/explore/post-tags')) {
        detailAttempts += 1;
        if (detailAttempts === 1) {
          return new Response(JSON.stringify({ error: 'Temporary failure' }), {
            status: 503,
            statusText: 'Service Unavailable'
          });
        }
        return new Response(
          JSON.stringify({
            tags: [],
            fileUrl: 'https://d.furaffinity.net/art/artist/full.png'
          }),
          { status: 200 }
        );
      }
      return new Response(JSON.stringify({ bindings: {} }), { status: 200 });
    })
  );
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } }
  });
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={retryPost}
          prevPost={null}
          nextPost={null}
          supportsVote={false}
          canVote={false}
          canFavorite={false}
          favorited={false}
          voted={null}
          voteBusy={false}
          favoriteBusy={false}
          backLabel="Back"
          hasPrev={false}
          hasNext={false}
          onGoRelative={vi.fn()}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });
  await waitFor(
    () => container.textContent?.includes('Temporary failure') ?? false
  );

  const retry = Array.from(container.querySelectorAll('button')).find(
    (button) => button.textContent === 'Retry'
  );
  if (!retry) throw new Error('Retry button was not rendered');
  await act(async () => retry.click());
  await waitFor(
    () =>
      container.querySelector('img.file-detail-media')?.getAttribute('src') ===
      'https://d.furaffinity.net/art/artist/full.png'
  );

  expect(detailAttempts).toBe(2);
  expect(container.textContent).not.toContain('Temporary failure');
});

it('never draws the tags or the error of the post open before', async () => {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (!url.includes('/explore/post-tags')) return Response.json({ bindings: {}, tags: [], artists: [] });
      if (url.includes('tagged')) return Response.json({ tags: [{ tag: 'earlier_tag', category: 'artist' }], fileUrl: null });
      return Response.json({ error: 'Earlier failure' }, { status: 503 });
    })
  );
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const container = document.createElement('div');
  root = createRoot(container);
  // What each commit draws, before the effects that follow it.
  const drawn: string[] = [];
  function Page({ open }: { open: ExplorePost }) {
    useLayoutEffect(() => {
      drawn.push(container.textContent ?? '');
    });
    return (
      <ExploreDetailPanel
        post={open}
        prevPost={null}
        nextPost={null}
        supportsVote={false}
        canVote={false}
        canFavorite={false}
        favorited={false}
        voted={null}
        voteBusy={false}
        favoriteBusy={false}
        backLabel="Back"
        hasPrev={false}
        hasNext={false}
        onGoRelative={vi.fn()}
        onClose={vi.fn()}
        onVote={vi.fn()}
        onFavorite={vi.fn()}
        onSelectTag={vi.fn()}
        onOpenRelated={vi.fn()}
      />
    );
  }
  const show = (remoteId: string, changes: Partial<ExplorePost> = {}) =>
    act(async () =>
      root?.render(
        <QueryClientProvider client={queryClient}>
          <Page open={{ ...post, remoteId, ...changes }} />
        </QueryClientProvider>
      )
    );
  const other: Partial<ExplorePost> = {
    engine: 'e621',
    fileUrl: 'https://static1.e621.net/full.png',
    tags: [{ tag: 'own_tag', category: 'artist' }]
  };

  await show('tagged', { engine: 'gelbooru', fileUrl: 'https://rule34.xxx/images/1.png' });
  await waitFor(() => container.textContent?.includes('earlier_tag') ?? false);
  drawn.length = 0;
  await show('next', other);
  expect(drawn[0]).toContain('own_tag');
  expect(drawn[0]).not.toContain('earlier_tag');

  await show('failing');
  await waitFor(() => container.textContent?.includes('Earlier failure') ?? false);
  drawn.length = 0;
  await show('failing-too');
  expect(drawn[0]).not.toContain('Earlier failure');
});

it('opens fullscreen when the picture is double-clicked', async () => {
  const queryClient = new QueryClient();
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={{ ...post, fileUrl: 'https://d.furaffinity.net/full.png' }}
          prevPost={null}
          nextPost={null}
          supportsVote={false}
          canVote={false}
          canFavorite={false}
          favorited={false}
          voted={null}
          voteBusy={false}
          favoriteBusy={false}
          backLabel="Back"
          hasPrev={false}
          hasNext={false}
          onGoRelative={vi.fn()}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });
  const picture = container.querySelector('img.file-detail-media');
  if (!picture) throw new Error('Picture was not rendered');

  await act(async () => {
    picture.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
  });

  expect(
    container.querySelector('.file-detail-media-wrap')?.classList.contains('is-fullscreen')
  ).toBe(true);
});

it('swipes to the previous post when only the gallery bridge knows it', async () => {
  // Opened from a gallery file: the neighbour is a gallery file, not an
  // explore post, so prevPost is null while hasPrev is true.
  const onGoRelative = vi.fn();
  const queryClient = new QueryClient();
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <ExploreDetailPanel
          post={{ ...post, fileUrl: 'https://d.furaffinity.net/full.png' }}
          prevPost={null}
          nextPost={null}
          supportsVote={false}
          canVote={false}
          canFavorite={false}
          favorited={false}
          voted={null}
          voteBusy={false}
          favoriteBusy={false}
          backLabel="Back to library"
          hasPrev
          hasNext
          onGoRelative={onGoRelative}
          onClose={vi.fn()}
          onVote={vi.fn()}
          onFavorite={vi.fn()}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });
  const frame = container.querySelector('.file-detail-frame');
  if (!frame) throw new Error('Frame was not rendered');
  const touch = (type: string, clientX: number) => {
    const event = new Event(type, { bubbles: true, cancelable: true });
    Object.assign(event, {
      touches: type === 'touchend' ? [] : [{ clientX, clientY: 300 }]
    });
    frame.dispatchEvent(event);
  };

  await act(async () => {
    touch('touchstart', 100);
    touch('touchmove', 200);
    touch('touchmove', 320);
    touch('touchend', 320);
  });
  await waitFor(() => onGoRelative.mock.calls.length > 0);

  expect(onGoRelative).toHaveBeenCalledWith(-1);
  // The next post is not loaded yet, so its slot says so instead of staying blank.
  expect(container.querySelector('.file-detail-panel-next [role="status"]')?.textContent).toContain('Loading more posts');
});

const renderWithKeys = async (permissions: { canVote: boolean; canFavorite: boolean }) => {
  const handlers = {
    onGoRelative: vi.fn(),
    onClose: vi.fn(),
    onVote: vi.fn(),
    onFavorite: vi.fn()
  };
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <ExploreDetailPanel
          post={{ ...post, fileUrl: 'https://d.furaffinity.net/full.png' }}
          prevPost={null}
          nextPost={null}
          supportsVote
          canVote={permissions.canVote}
          canFavorite={permissions.canFavorite}
          favorited={false}
          voted={null}
          voteBusy={false}
          favoriteBusy={false}
          backLabel="Back"
          hasPrev
          hasNext
          {...handlers}
          onSelectTag={vi.fn()}
          onOpenRelated={vi.fn()}
        />
      </QueryClientProvider>
    );
  });
  const press = async (key: string, target: EventTarget = window) => {
    const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
    await act(async () => {
      target.dispatchEvent(event);
    });
    return event;
  };
  const fullscreen = () =>
    container.querySelector('.file-detail-media-wrap')?.classList.contains('is-fullscreen');
  return { container, handlers, press, fullscreen };
};

it('leaves fullscreen on the first Esc and the post only on the second', async () => {
  const { handlers, press, fullscreen } = await renderWithKeys({
    canVote: true,
    canFavorite: true
  });

  await press('f');
  expect(fullscreen()).toBe(true);
  await press('Escape');
  expect(fullscreen()).toBe(false);
  expect(handlers.onClose).not.toHaveBeenCalled();
  await press('Escape');
  expect(handlers.onClose).toHaveBeenCalledTimes(1);
});

it('steps, votes and favorites from the keyboard, but not from a text field', async () => {
  const { container, handlers, press } = await renderWithKeys({
    canVote: true,
    canFavorite: true
  });

  await press('ArrowLeft');
  await press('ArrowRight');
  expect(handlers.onGoRelative.mock.calls).toEqual([[-1], [1]]);
  await press('+');
  await press('-');
  expect(handlers.onVote.mock.calls).toEqual([[1], [-1]]);
  await press('Enter');
  expect(handlers.onFavorite).toHaveBeenCalledTimes(1);

  const field = document.createElement('input');
  container.append(field);
  await press('ArrowLeft', field);
  expect(handlers.onGoRelative).toHaveBeenCalledTimes(2);
  // The space bar scrolls the panel when there is no video to play.
  expect((await press(' ')).defaultPrevented).toBe(false);
});

it('ignores the vote and favorite keys when the site does not allow them', async () => {
  const { handlers, press } = await renderWithKeys({ canVote: false, canFavorite: false });

  await press('+');
  await press('-');
  await press('Enter');

  expect(handlers.onVote).not.toHaveBeenCalled();
  expect(handlers.onFavorite).not.toHaveBeenCalled();
});
