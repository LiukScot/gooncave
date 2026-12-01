// @vitest-environment happy-dom

import { act, type ComponentProps } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { ExploreCard } from './ExploreCard';

import type { ExplorePost } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let observers: {
  callback: IntersectionObserverCallback;
  options?: IntersectionObserverInit;
}[] = [];
// The card watches the viewport twice: closely to pause media, widely to release it.
const closeObserver = () =>
  observers.findLast((observer) => observer.options?.rootMargin === '220px 0px');
const wideObserver = () =>
  observers.findLast(
    (observer) => observer.options?.rootMargin === `${window.innerHeight}px 0px`
  );

class IntersectionObserverMock implements IntersectionObserver {
  readonly root = null;
  readonly rootMargin = '0px';
  readonly scrollMargin = '0px';
  readonly thresholds = [0];

  constructor(
    callback: IntersectionObserverCallback,
    options?: IntersectionObserverInit
  ) {
    observers.push({ callback, options });
  }

  disconnect = vi.fn();
  observe = vi.fn();
  takeRecords = vi.fn(() => []);
  unobserve = vi.fn();
}

Object.assign(globalThis, { IntersectionObserver: IntersectionObserverMock });

const post: ExplorePost = {
  remoteId: '123',
  previewUrl: 'https://static.example/123.jpg',
  sampleUrl: null,
  fileUrl: 'https://static.example/123.jpg',
  width: 100,
  height: 100,
  score: 42,
  rating: null,
  md5: null,
  createdAt: null,
  tags: [],
  favCount: null,
  uploader: null,
  fileExt: 'jpg',
  fileSize: null,
  favorited: false,
  voted: null,
  siteId: 'e621',
  siteName: 'e621',
  engine: 'e621',
  sourceUrl: 'https://e621.net/posts/123',
  parentId: null,
  hasChildren: false,
  poolIds: []
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  observers = [];
});

it('combines the Explore upvote and score without exposing a downvote', async () => {
  const onVote = vi.fn();
  const onOpen = vi.fn();
  const container = document.createElement('div');
  root = createRoot(container);

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[post]}
        hasRelations={() => true}
        supportsVote={() => true}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => ['red_fox']}
        onOpen={onOpen}
        onVote={onVote}
        onFavorite={() => undefined}
      />
    );
  });

  const upvote = container.querySelector<HTMLButtonElement>(
    '[data-test-id="explore-upvote"]'
  );
  expect(upvote?.getAttribute('aria-label')).toBe('Upvote; score 42');
  expect(upvote?.textContent).toContain('42');
  expect(container.querySelector('[data-test-id="explore-subscription-reasons"]'))
    .not.toBeNull();
  expect(container.querySelector('button[aria-label="Vote down"]')).toBeNull();
  const relations = container.querySelector(
    '[data-test-id="explore-relations"]'
  );
  expect(relations?.closest('.explore-card-bottom-left')).not.toBeNull();
  expect(upvote?.closest('.explore-card-actions')).not.toBeNull();
  expect(upvote?.nextElementSibling?.getAttribute('aria-label'))
    .toBe('Favorite');

  await act(async () => upvote?.click());
  expect(onVote).toHaveBeenCalledWith(post, 1);
  expect(onOpen).not.toHaveBeenCalled();
});

it('marks a completed upvote with the voted visual state', async () => {
  const container = document.createElement('div');
  root = createRoot(container);

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[post]}
        hasRelations={() => false}
        supportsVote={() => true}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => 1}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={() => undefined}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });

  const upvote = container.querySelector<HTMLButtonElement>(
    '[data-test-id="explore-upvote"]'
  );
  expect(upvote?.classList.contains('is-voted')).toBe(true);
  expect(upvote?.getAttribute('aria-pressed')).toBe('true');
  expect(upvote?.getAttribute('aria-label')).toBe('Undo upvote; score 42');
});

it('shows the score without a vote arrow when the site cannot vote', async () => {
  const container = document.createElement('div');
  root = createRoot(container);

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[post]}
        hasRelations={() => false}
        supportsVote={() => false}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={() => undefined}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });

  expect(container.querySelector('[data-test-id="explore-upvote"]')).toBeNull();
  expect(container.querySelector('[data-test-id="explore-score"]')?.textContent).toBe('Score 42');
});

it('plays a video inline without opening the post', async () => {
  const onOpen = vi.fn();
  const container = document.createElement('div');
  root = createRoot(container);
  const videoPost = {
    ...post,
    fileUrl: 'https://static.example/123.webm',
    fileExt: 'webm'
  };

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[videoPost]}
        hasRelations={() => false}
        supportsVote={() => false}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={onOpen}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });

  const play = container.querySelector<HTMLButtonElement>(
    '[data-test-id="explore-video-play"]'
  );
  expect(play?.getAttribute('aria-label')).toBe('Play video 123 from e621');

  await act(async () => play?.click());

  const video = container.querySelector<HTMLVideoElement>(
    '[data-test-id="explore-inline-video"]'
  );
  expect(video?.src).toBe('https://static.example/123.webm');
  expect(video?.autoplay).toBe(true);
  expect(video?.muted).toBe(true);
  // Only the app's own play/pause and time track, not the browser's bar.
  expect(video?.controls).toBe(false);
  expect(container.querySelector('[aria-label="Pause"]')).not.toBeNull();
  expect(container.querySelector('input[aria-label="Seek"]')).not.toBeNull();
  expect(onOpen).not.toHaveBeenCalled();
  // The picture itself is the way to the post's page.
  await act(async () => video?.click());
  expect(onOpen).toHaveBeenCalledWith(videoPost);
});

it('pauses an inline video when it leaves the viewport', async () => {
  const container = document.createElement('div');
  root = createRoot(container);
  const videoPost = {
    ...post,
    fileUrl: 'https://static.example/123.webm',
    fileExt: 'webm'
  };

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[videoPost]}
        hasRelations={() => false}
        supportsVote={() => false}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={() => undefined}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });

  await act(async () => {
    container.querySelector<HTMLButtonElement>(
      '[data-test-id="explore-video-play"]'
    )?.click();
  });

  const video = container.querySelector<HTMLVideoElement>(
    '[data-test-id="explore-inline-video"]'
  );
  const pause = vi.spyOn(video!, 'pause').mockImplementation(() => undefined);
  expect(closeObserver()).toBeDefined();

  await act(async () => {
    closeObserver()?.callback(
      [{ isIntersecting: false } as IntersectionObserverEntry],
      {} as IntersectionObserver
    );
  });

  expect(pause).toHaveBeenCalledOnce();
});

it('swaps an offscreen gif for its static sample', async () => {
  const container = document.createElement('div');
  root = createRoot(container);
  const gifPost = {
    ...post,
    sampleUrl: 'https://static.example/123-sample.jpg',
    fileUrl: 'https://static.example/123.gif',
    fileExt: 'gif'
  };

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[gifPost]}
        hasRelations={() => false}
        supportsVote={() => false}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={() => undefined}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });

  expect(container.querySelector<HTMLImageElement>('img')?.src).toBe(
    'https://static.example/123.gif'
  );

  await act(async () => {
    closeObserver()?.callback(
      [{ isIntersecting: false } as IntersectionObserverEntry],
      {} as IntersectionObserver
    );
  });

  expect(container.querySelector<HTMLImageElement>('img')?.src).toBe(
    'https://static.example/123-sample.jpg'
  );
});

it('releases the image of a card far from the viewport and keeps its height', async () => {
  const container = document.createElement('div');
  root = createRoot(container);

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[post]}
        hasRelations={() => false}
        supportsVote={() => false}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={() => undefined}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });
  expect(container.querySelector('img')).not.toBeNull();

  const away = (isIntersecting: boolean) =>
    act(async () => {
      wideObserver()?.callback(
        [
          {
            isIntersecting,
            boundingClientRect: { height: 312 }
          } as IntersectionObserverEntry
        ],
        {} as IntersectionObserver
      );
    });
  await away(false);
  expect(container.querySelector('img')).toBeNull();
  expect(
    container.querySelector<HTMLElement>('[data-test-id="explore-card-placeholder"]')
      ?.style.height
  ).toBe('312px');

  await away(true);
  expect(container.querySelector('img')).not.toBeNull();
});

it('keeps the held height of a card without a known ratio until its picture loads again', async () => {
  const container = document.createElement('div');
  root = createRoot(container);
  const unsized = { ...post, width: null, height: null };

  await act(async () => {
    root?.render(
      <ExploreCard
        posts={[unsized]}
        hasRelations={() => false}
        supportsVote={() => false}
        canFavorite={() => true}
        favorited={() => false}
        voted={() => null}
        voteBusy={() => false}
        favoriteBusy={() => false}
        sourceIcon={() => ({ key: 'furaffinity', label: 'FurAffinity', iconUrl: null })}
        subscriptionReasons={() => null}
        onOpen={() => undefined}
        onVote={() => undefined}
        onFavorite={() => undefined}
      />
    );
  });

  const away = (isIntersecting: boolean) =>
    act(async () => {
      wideObserver()?.callback(
        [
          {
            isIntersecting,
            boundingClientRect: { height: 140 }
          } as IntersectionObserverEntry
        ],
        {} as IntersectionObserver
      );
    });
  const card = () => container.querySelector<HTMLElement>('[data-test-id="explore-card"]');
  await away(false);
  await away(true);
  expect(card()?.style.height).toBe('140px');

  await act(async () => {
    container.querySelector('img')?.dispatchEvent(new Event('load'));
  });
  expect(card()?.style.height).toBe('');
});

describe('redrawing', () => {
  type CardProps = ComponentProps<typeof ExploreCard>;
  // Callbacks are new each time, like the ones every ExploreView render passes; actions are not.
  const onOpen = vi.fn();
  const onVote = vi.fn();
  const onFavorite = vi.fn();
  const show = async (container: HTMLElement, changes: Partial<CardProps> = {}) => {
    root ??= createRoot(container);
    await act(async () => {
      root?.render(
        <ExploreCard
          selectKey="e621:123"
          posts={[post]}
          hasRelations={() => false}
          supportsVote={() => true}
          canFavorite={() => true}
          favorited={() => false}
          voted={() => null}
          voteBusy={() => false}
          favoriteBusy={() => false}
          sourceIcon={() => ({ key: 'e621', label: 'e621', iconUrl: null })}
          subscriptionReasons={() => null}
          onOpen={onOpen}
          onVote={onVote}
          onFavorite={onFavorite}
          {...changes}
        />
      );
    });
  };

  it('skips a card that would look the same', async () => {
    const container = document.createElement('div');
    const own = { ...post };
    await show(container, { posts: [own] });
    // Only a redraw would read the new score from the same post.
    own.score = 99;
    await show(container, { posts: [own] });
    expect(container.querySelector('[data-test-id="explore-upvote"]')?.textContent).toBe('42');
  });

  it.each<[string, Partial<CardProps>]>([
    ['selectKey', { selectKey: 'e621:456' }],
    ['selected', { selected: true }],
    ['posts', { posts: [{ ...post, score: 43 }] }],
    ['a new copy', { posts: [post, { ...post, siteId: 'other' }] }],
    ['hasRelations', { hasRelations: () => true }],
    ['supportsVote', { supportsVote: () => false }],
    ['canFavorite', { canFavorite: () => false }],
    ['favorited', { favorited: () => true }],
    ['voted', { voted: () => 1 }],
    ['voteBusy', { voteBusy: () => true }],
    ['favoriteBusy', { favoriteBusy: () => true }],
    ['the source name', { sourceIcon: () => ({ key: 'e621', label: 'Other', iconUrl: null }) }],
    ['the source icon', { sourceIcon: () => ({ key: 'local', label: 'e621', iconUrl: null }) }],
    ['the source icon picture', { sourceIcon: () => ({ key: 'e621', label: 'e621', iconUrl: 'https://static.example/icon.png' }) }],
    ['subscriptionReasons', { subscriptionReasons: () => ['red_fox'] }]
  ])('shows a change of %s', async (_, changes) => {
    const container = document.createElement('div');
    await show(container);
    const before = container.innerHTML;
    await show(container, changes);
    expect(container.innerHTML).not.toBe(before);
  });

  it.each(['onOpen', 'onVote', 'onFavorite'] as const)('runs a replaced %s', async (name) => {
    const container = document.createElement('div');
    const replaced = vi.fn();
    const selector = {
      onOpen: '[data-test-id="explore-card"]',
      onVote: '[data-test-id="explore-upvote"]',
      onFavorite: '[aria-label="Favorite"]'
    }[name];
    await show(container);
    await show(container, { [name]: replaced });
    await act(async () => container.querySelector<HTMLButtonElement>(selector)?.click());
    expect(replaced).toHaveBeenCalledOnce();
  });
});
