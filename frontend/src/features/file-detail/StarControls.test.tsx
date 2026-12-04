// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { NavArrows, StarOverlay, StarUndo } from './StarControls';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const render = (node: React.ReactNode) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(node));
};

const star = (overrides: Partial<Parameters<typeof StarOverlay>[0]> = {}) => (
  <StarOverlay starsEnabled cooldownText={null} pending={false} busy={false} title="Give a star (S)" onGive={vi.fn()} {...overrides} />
);

it('offers a star, shows the cooldown only while it can be undone, and hides otherwise', () => {
  const onGive = vi.fn();
  render(star({ onGive }));
  act(() => document.querySelector<HTMLButtonElement>('[aria-label="Give a star"]')?.click());
  expect(onGive).toHaveBeenCalledTimes(1);
  act(() => root?.render(star({ cooldownText: '3h', pending: true })));
  expect(document.body.textContent).toBe('3h');
  act(() => root?.render(star({ cooldownText: '3h' })));
  expect(document.body.textContent).toBe('');
  act(() => root?.render(star({ starsEnabled: false })));
  expect(document.body.textContent).toBe('');
});

it('undoes a star from its capsule', () => {
  const onUndo = vi.fn();
  render(<StarUndo onUndo={onUndo} />);
  act(() => document.querySelector('button')?.click());
  expect(onUndo).toHaveBeenCalledTimes(1);
});

it('moves by one file each way and disables an arrow at the end', () => {
  const onGo = vi.fn();
  render(<NavArrows peek hasPrev={false} hasNext prevTitle="Previous" nextTitle="Next" onGo={onGo} />);
  const [prev, next] = document.querySelectorAll('button');
  expect(prev.disabled).toBe(true);
  expect(next.className).toContain('file-detail-nav-peek');
  act(() => next.click());
  expect(onGo).toHaveBeenCalledWith(1);
});
