// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useLoadMoreSentinel } from './useLoadMoreSentinel';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

type Watch = { callback: IntersectionObserverCallback; disconnect: ReturnType<typeof vi.fn> };
const watches: Watch[] = [];
class FakeObserver {
  disconnect = vi.fn();
  constructor(callback: IntersectionObserverCallback) {
    watches.push({ callback, disconnect: this.disconnect });
  }
  observe() {}
}
vi.stubGlobal('IntersectionObserver', FakeObserver);

let root: ReturnType<typeof createRoot> | null = null;

function Sentinel({ enabled, onVisible }: { enabled: boolean; onVisible: () => void }) {
  const ref = useLoadMoreSentinel(enabled, onVisible);
  return <div ref={ref} />;
}

const show = (enabled: boolean, onVisible: () => void) =>
  act(() => root?.render(<Sentinel enabled={enabled} onVisible={onVisible} />));

const cross = (isIntersecting: boolean) =>
  watches.at(-1)?.callback([{ isIntersecting } as IntersectionObserverEntry], {} as IntersectionObserver);

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  watches.length = 0;
});

it('loads the next page when the end of the list comes near, and stops watching when disabled', () => {
  root = createRoot(document.createElement('div'));
  const onVisible = vi.fn();
  show(true, onVisible);
  cross(false);
  expect(onVisible).not.toHaveBeenCalled();
  cross(true);
  expect(onVisible).toHaveBeenCalledOnce();
  show(false, onVisible);
  expect(watches[0]?.disconnect).toHaveBeenCalled();
  expect(watches).toHaveLength(1);
});
