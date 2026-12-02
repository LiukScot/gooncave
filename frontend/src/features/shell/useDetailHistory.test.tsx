// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useDetailHistory } from './useDetailHistory';

import { useExploreUiStore } from '@/stores/exploreUiStore';

const navigate = vi.fn();
const back = vi.fn();
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => navigate,
  useRouter: () => ({ history: { back } })
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
type Props = Parameters<typeof useDetailHistory>[0];

const mount = (initial: Props) => {
  let latest!: ReturnType<typeof useDetailHistory>;
  function Probe(props: Props) {
    latest = useDetailHistory(props);
    return null;
  }
  root = createRoot(document.createElement('div'));
  const render = (props: Props) => act(() => root?.render(<Probe {...props} />));
  render(initial);
  return { get: () => latest, render };
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.clearAllMocks();
});

const openFile = () => 'f1';

it('pops the detail entry it pushed, and replaces the URL otherwise', () => {
  const shell = mount({ urlFileId: 'f1', fullscreen: false, fileId: openFile });
  shell.get().detailEntryPushedRef.current = true;
  act(() => shell.get().closeDetail());
  expect(back).toHaveBeenCalledTimes(1);
  act(() => shell.get().closeDetail());
  expect(navigate).toHaveBeenCalledWith({
    to: '/app/gallery',
    replace: true,
    search: { fileId: undefined, fs: undefined }
  });
});

it('forgets the pushed entry once the URL loses the file', () => {
  useExploreUiStore.setState({ fileOpensFromHistory: true });
  const shell = mount({ urlFileId: 'f1', fullscreen: false, fileId: openFile });
  shell.get().detailEntryPushedRef.current = true;
  shell.render({ urlFileId: undefined, fullscreen: false, fileId: openFile });
  expect(shell.get().detailEntryPushedRef.current).toBe(false);
  expect(useExploreUiStore.getState().fileOpensFromHistory).toBe(false);
});

it('pushes fullscreen with the open file before the URL has it, and pops it to leave', () => {
  const shell = mount({ urlFileId: undefined, fullscreen: false, fileId: openFile });
  act(() => shell.get().setFullscreen(true));
  expect(navigate).toHaveBeenCalledWith({ to: '/app/gallery', search: { fileId: 'f1', fs: true } });
  shell.render({ urlFileId: 'f1', fullscreen: true, fileId: openFile });
  act(() => shell.get().setFullscreen(false));
  expect(back).toHaveBeenCalledTimes(1);
});

it('replaces the URL to leave a fullscreen it did not push', () => {
  const shell = mount({ urlFileId: 'f1', fullscreen: true, fileId: openFile });
  act(() => shell.get().setFullscreen(true));
  shell.render({ urlFileId: 'f1', fullscreen: false, fileId: openFile });
  act(() => shell.get().setFullscreen(false));
  expect(back).not.toHaveBeenCalled();
  expect(navigate).toHaveBeenLastCalledWith({
    to: '/app/gallery',
    replace: true,
    search: { fileId: 'f1', fs: undefined }
  });
});
