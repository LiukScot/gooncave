// @vitest-environment happy-dom

import { act, useRef } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useSettingsSlide } from './settingsSlide';

type Listener = (event: { fromLocation?: { pathname: string }; toLocation: { pathname: string } }) => void;
const router = vi.hoisted(() => ({ listeners: new Map<string, Listener>() }));
vi.mock('@tanstack/react-router', () => ({
  useRouter: () => ({
    subscribe: (name: string, listener: Listener) => {
      router.listeners.set(name, listener);
      return () => router.listeners.delete(name);
    }
  })
}));
const swipe = vi.hoisted(() => ({ running: false }));
vi.mock('@/lib/edgeSwipeBack', () => ({ isSwipeBackRunning: () => swipe.running }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let reducedMotion = false;

function Stage() {
  const stageRef = useRef<HTMLDivElement>(null);
  const leavingRef = useRef<HTMLDivElement>(null);
  useSettingsSlide(stageRef, leavingRef);
  return (
    <div className="shell">
      <div ref={stageRef} className="stage">
        <div className="settings-page">Extra</div>
        <div ref={leavingRef} className="leaving" />
      </div>
    </div>
  );
}

const navigate = (from: string, to: string) => {
  act(() => router.listeners.get('onBeforeNavigate')?.({ fromLocation: { pathname: from }, toLocation: { pathname: to } }));
  act(() => router.listeners.get('onRendered')?.({ toLocation: { pathname: to } }));
};
const stage = () => document.querySelector<HTMLElement>('.stage')!;
const page = () => document.querySelector<HTMLElement>('.stage > .settings-page')!;
const leaving = () => document.querySelector<HTMLElement>('.leaving')!;

beforeEach(async () => {
  vi.useFakeTimers();
  reducedMotion = false;
  swipe.running = false;
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: query.includes('reduce') && reducedMotion }));
  const host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root?.render(<Stage />));
});

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('useSettingsSlide', () => {
  it('slides a Settings page in over a copy of the one left, then clears both', () => {
    navigate('/app/settings', '/app/settings/extra');
    expect(stage().dataset.slide).toBe('push');
    expect(leaving().children).toHaveLength(1);
    expect((leaving().firstElementChild as HTMLElement).inert).toBe(true);

    act(() => page().dispatchEvent(new Event('animationend')));
    expect(stage().dataset.slide).toBeUndefined();
    expect(leaving().children).toHaveLength(0);
    expect(page().style.minHeight).toBe('');
  });

  it('slides back out on the way to the Settings list', () => {
    navigate('/app/settings/extra', '/app/settings');
    expect(stage().dataset.slide).toBe('pop');
  });

  it('clears the copy even when the animation never ends', () => {
    navigate('/app/settings', '/app/settings/extra');
    act(() => vi.advanceTimersByTime(1500));
    expect(stage().dataset.slide).toBeUndefined();
    expect(leaving().children).toHaveLength(0);
  });

  it('changes the page at once for reduced motion, a swipe back, or a page outside Settings', () => {
    reducedMotion = true;
    navigate('/app/settings', '/app/settings/extra');
    expect(stage().dataset.slide).toBeUndefined();

    reducedMotion = false;
    swipe.running = true;
    navigate('/app/settings/extra', '/app/settings');
    expect(stage().dataset.slide).toBeUndefined();

    swipe.running = false;
    navigate('/app/settings', '/app/gallery');
    expect(stage().dataset.slide).toBeUndefined();
    expect(leaving().children).toHaveLength(0);
  });

  it('drops a slide still running when the next navigation starts', () => {
    navigate('/app/settings', '/app/settings/extra');
    act(() =>
      router.listeners.get('onBeforeNavigate')?.({
        fromLocation: { pathname: '/app/settings/extra' },
        toLocation: { pathname: '/app/gallery' }
      })
    );
    expect(stage().dataset.slide).toBeUndefined();
    expect(leaving().children).toHaveLength(0);
  });

  it('stops listening to the router when Settings closes', async () => {
    await act(async () => root?.unmount());
    root = null;
    expect(router.listeners.size).toBe(0);
  });
});
