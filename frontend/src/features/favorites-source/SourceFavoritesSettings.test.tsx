// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { SourceFavoritesSettings, type SourceFavoritesSettingsProps } from './SourceFavoritesSettings';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let host: HTMLDivElement;

const render = (overrides: Partial<SourceFavoritesSettingsProps>) => {
  const idle = { loading: false, error: null };
  const props: SourceFavoritesSettingsProps = {
    sources: [{ key: 'e621', label: 'e621' }] as SourceFavoritesSettingsProps['sources'],
    sourceProgress: { total: 10, matched: 2, failed: 3, pending: 5, queued: 4 },
    sourceState: idle,
    sourceProgressSegments: { matched: 20, failed: 30, pending: 50 },
    displaySet: new Set(['e621']),
    targetSet: new Set(['e621']),
    saucenaoReady: false,
    credentialsState: idle,
    credentialLastProvider: null,
    credentialInputs: { E621: { username: '', apiKey: '' }, SAUCENAO: { username: '', apiKey: '' } } as SourceFavoritesSettingsProps['credentialInputs'],
    credentialExpanded: {} as SourceFavoritesSettingsProps['credentialExpanded'],
    toggleDisplaySource: vi.fn(),
    toggleTargetSource: vi.fn(),
    setAllDisplay: vi.fn(),
    setAllTargets: vi.fn(),
    searchAgain: vi.fn(async () => {}),
    logoutCredential: vi.fn(async () => {}),
    saveCredential: vi.fn(async () => {}),
    updateCredentialInput: vi.fn(),
    setCredentialExpanded: vi.fn(),
    ...overrides
  };
  host = document.createElement('div');
  root = createRoot(host);
  act(() => root!.render(<SourceFavoritesSettings {...props} />));
  return props;
};

const searchAgainButton = () =>
  [...host.querySelectorAll('button')].find((button) => button.textContent?.startsWith('Search again'))!;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it('says how many files are left and searches again the files without a source', () => {
  const props = render({});
  expect(host.querySelector('[role=status]')?.textContent).toBe('4 files left to search now');
  expect(searchAgainButton().textContent).toBe('Search again files without a source (3)');
  act(() => searchAgainButton().click());
  expect(props.searchAgain).toHaveBeenCalledOnce();
});

it('asks for a Target before anything is searched, and has nothing to search again without failures', () => {
  render({ targetSet: new Set(), sourceProgress: { total: 10, matched: 0, failed: 0, pending: 10, queued: 0 } });
  expect(host.querySelector('[role=status]')?.textContent).toBe('Choose a Target below to start searching.');
  expect(searchAgainButton().disabled).toBe(true);
});
