// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useExplorePostUrlSync } from './useExplorePostUrlSync';

import type { ExplorePost } from '@/api';

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(async () => undefined),
  transitionView: vi.fn((_name: string, update: () => void) => update())
}));
vi.mock('@tanstack/react-router', () => ({ useNavigate: () => mocks.navigate }));
vi.mock('@/lib/viewTransitions', () => ({ transitionView: mocks.transitionView }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const post = (remoteId: string) => ({ siteId: 'site', remoteId }) as ExplorePost;

type Props = Parameters<typeof useExplorePostUrlSync>[0];
let root: ReturnType<typeof createRoot> | null = null;
let props: Props;

function Probe(next: Props) {
  useExplorePostUrlSync(next);
  return null;
}

const render = (changes: Partial<Props> = {}) => {
  props = { ...props, ...changes };
  act(() => root?.render(<Probe {...props} />));
};

/** The `search` the last navigation wrote, applied to an empty URL. */
const writtenSearch = () => {
  const call = mocks.navigate.mock.calls.at(-1) as unknown as [{ replace: boolean; search: (p: object) => object }];
  return { replace: call[0].replace, search: call[0].search({}) };
};

beforeEach(() => {
  mocks.navigate.mockClear();
  mocks.transitionView.mockClear();
  root = createRoot(document.createElement('div'));
  props = {
    enabled: true,
    urlPostKey: undefined,
    pendingPost: null,
    posts: [post('1'), post('2')],
    selectedPost: null,
    setSelectedPost: vi.fn(),
    stepTo: vi.fn(),
    swipedPostRef: { current: null },
    entryPushedRef: { current: false },
    closeRequestedRef: { current: false }
  };
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it('opens the post a link names once the results hold it', () => {
  render({ urlPostKey: 'site:9' });
  expect(props.stepTo).not.toHaveBeenCalled();
  render({ posts: [...props.posts, post('9')] });
  expect(props.stepTo).toHaveBeenCalledWith(post('9'));
});

it('opens the swiped post when the results do not hold it', () => {
  props.swipedPostRef.current = post('9');
  render({ urlPostKey: 'site:9' });
  expect(props.setSelectedPost).toHaveBeenCalledWith(post('9'));
});

it('pushes an entry for a post opened in the app, and replaces it moving to the next', () => {
  render({ selectedPost: post('1') });
  expect(writtenSearch()).toEqual({ replace: false, search: { post: 'site:1' } });
  expect(props.entryPushedRef.current).toBe(true);
  render({ urlPostKey: 'site:1' });
  render({ selectedPost: post('2') });
  expect(writtenSearch()).toEqual({ replace: true, search: { post: 'site:2' } });
});

it('drops the post from the URL when the app closes it', () => {
  render({ urlPostKey: 'site:1', selectedPost: post('1') });
  props.entryPushedRef.current = true;
  render({ selectedPost: null });
  expect(writtenSearch()).toEqual({ replace: true, search: { post: undefined } });
  expect(props.entryPushedRef.current).toBe(false);
});

it('closes the post on a browser back, animating only a close asked for in the app', () => {
  render({ urlPostKey: 'site:1', selectedPost: post('1') });
  render({ urlPostKey: undefined });
  expect(props.setSelectedPost).toHaveBeenLastCalledWith(null);
  expect(mocks.transitionView).not.toHaveBeenCalled();

  render({ urlPostKey: 'site:1' });
  props.closeRequestedRef.current = true;
  render({ urlPostKey: undefined });
  expect(mocks.transitionView).toHaveBeenCalledOnce();
  expect(props.closeRequestedRef.current).toBe(false);
});

it('leaves the URL alone while off or while a handed-over post is opening', () => {
  render({ enabled: false, selectedPost: post('1') });
  render({ enabled: true, urlPostKey: 'site:5', pendingPost: { post: post('5'), anchors: false } as Props['pendingPost'] });
  expect(mocks.navigate).not.toHaveBeenCalled();
  expect(props.stepTo).not.toHaveBeenCalled();
});
