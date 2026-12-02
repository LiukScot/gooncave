// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useDetailKeyboard } from './useDetailKeyboard';

import { api } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
const videoRef = { current: null };

const mount = (handlers: Parameters<typeof useDetailKeyboard>[2]) => {
  vi.spyOn(api, 'getShortcuts').mockReturnValue(new Promise(() => undefined));
  function Probe() {
    useDetailKeyboard(true, videoRef, handlers);
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() =>
    root?.render(
      <QueryClientProvider client={new QueryClient()}>
        <Probe />
      </QueryClientProvider>
    )
  );
};

const press = (key: string) => {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
  window.dispatchEvent(event);
  return event;
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.restoreAllMocks();
});

it('runs the handler bound to the key and keeps the key from the page', () => {
  const next = vi.fn();
  mount({ next });
  expect(press('ArrowRight').defaultPrevented).toBe(true);
  expect(next).toHaveBeenCalledTimes(1);
});

it('leaves a key to the page when its action has no handler', () => {
  mount({ next: vi.fn() });
  // Enter is Favorite by default: with nothing to favorite it must still reach a focused button.
  expect(press('Enter').defaultPrevented).toBe(false);
});
