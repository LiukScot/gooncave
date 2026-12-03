// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useHiddenFiles } from './useHiddenFiles';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const mount = (onDropSent: (sent: ReadonlySet<string>) => void) => {
  let latest!: ReturnType<typeof useHiddenFiles>;
  function Probe() {
    latest = useHiddenFiles(onDropSent);
    return null;
  }
  root = createRoot(document.createElement('div'));
  act(() => root?.render(<Probe />));
  return () => latest;
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it('hides a deleted file until its delete is undone', () => {
  const hidden = mount(vi.fn());
  act(() => hidden().hideFile('a'));
  expect([...hidden().hiddenFiles]).toEqual(['a']);
  expect(hidden().hiddenFilesRef.current.has('a')).toBe(true);
  act(() => hidden().restoreFile('a'));
  expect(hidden().hiddenFiles.size).toBe(0);
});

it('drops only the files whose delete was sent, once', () => {
  const onDropSent = vi.fn();
  const hidden = mount(onDropSent);
  act(() => {
    hidden().hideFile('a');
    hidden().hideFile('b');
    hidden().markDeleteSent('a');
  });
  act(() => hidden().dropSentDeletes());
  expect([...onDropSent.mock.calls[0][0]]).toEqual(['a']);
  expect([...hidden().hiddenFiles]).toEqual(['b']);
  act(() => hidden().dropSentDeletes());
  expect(onDropSent).toHaveBeenCalledTimes(1);
});

it('keeps hiding a file deleted again after a sent delete was restored', () => {
  const onDropSent = vi.fn();
  const hidden = mount(onDropSent);
  act(() => {
    hidden().hideFile('a');
    hidden().markDeleteSent('a');
    hidden().hideFile('a');
  });
  act(() => hidden().dropSentDeletes());
  expect(onDropSent).not.toHaveBeenCalled();
  expect([...hidden().hiddenFiles]).toEqual(['a']);
});
