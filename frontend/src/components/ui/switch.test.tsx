// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { Switch } from './switch';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

it('is a checkbox announced as a switch, named by its label, that reports each change', () => {
  const onChange = vi.fn();
  const host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  act(() =>
    root!.render(
      <>
        <label htmlFor="s">Turn on logs</label>
        <Switch id="s" className="shrink-0" checked={false} onChange={onChange} />
      </>
    )
  );
  const input = host.querySelector('input')!;
  expect(input.type).toBe('checkbox');
  expect(input.getAttribute('role')).toBe('switch');
  expect(input.className).toBe('form-check-input shrink-0');
  expect(input.labels?.[0]?.textContent).toBe('Turn on logs');
  act(() => input.click());
  expect(onChange).toHaveBeenCalledTimes(1);
});
