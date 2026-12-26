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
    sources: [{ key: 'e621', label: 'e621', url: 'https://e621.net' }],
    sourceProgress: { total: 10, matched: 2, failed: 3, pending: 5, queued: 4 },
    sourceState: idle,
    initialized: true,
    sourceProgressSegments: { matched: 20, failed: 30, pending: 50 },
    targetSet: new Set(['e621']),
    saucenaoReady: false,
    credentialsState: idle,
    credentialLastProvider: null,
    credentialInputs: { E621: { username: '', apiKey: '' }, SAUCENAO: { username: '', apiKey: '' } } as SourceFavoritesSettingsProps['credentialInputs'],
    credentialExpanded: {} as SourceFavoritesSettingsProps['credentialExpanded'],
    toggleTargetSource: vi.fn(),
    chooseAnySite: vi.fn(),
    automatic: true,
    setAutomatic: vi.fn(),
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
  expect(searchAgainButton().textContent).toBe('Search again (3)');
  act(() => searchAgainButton().click());
  expect(props.searchAgain).toHaveBeenCalledOnce();
});

const button = (name: string) =>
  [...host.querySelectorAll('button')].find((item) => item.textContent?.startsWith(name))!;

it('accepts any site without disabling searches', () => {
  const props = render({ targetSet: new Set(), sourceProgress: { total: 10, matched: 0, failed: 0, pending: 10, queued: 0 } });
  expect(host.querySelector('[role=status]')?.textContent).toBe('Nothing left to search now');
  expect(searchAgainButton().disabled).toBe(true);
  act(() => button('Preferred sites').click());
  expect(button('Any site').getAttribute('aria-pressed')).toBe('true');
  expect(button('e621').getAttribute('aria-pressed')).toBe('false');
  expect(button('e621').querySelector('img')?.src).toContain('/site-logos/');
  act(() => button('e621').click());
  expect(props.toggleTargetSource).toHaveBeenCalledWith('e621');
  expect(props.setAutomatic).not.toHaveBeenCalled();
});

it('keeps preferred sites while paused and lets the reader clear them separately', () => {
  const props = render({ automatic: false, sourceProgress: { total: 1, matched: 0, pending: 1, failed: 0, queued: 0 } });
  expect(host.textContent).toContain('Automatic searches paused');
  act(() => host.querySelector<HTMLInputElement>('#automatic-sources')!.click());
  expect(props.setAutomatic).toHaveBeenCalledWith(true);
  act(() => button('Preferred sites').click());
  act(() => button('Any site').click());
  expect(props.chooseAnySite).toHaveBeenCalledOnce();
  expect(host.textContent).toContain('90 days');
});

it('does not present an empty library or editable defaults while loading', () => {
  render({ initialized: false });
  expect(host.querySelector('[role=status]')?.textContent).toContain('Loading');
  expect(host.querySelector('[role=switch]')).toBeNull();
});

it('does not offer to change settings when reading them failed', () => {
  render({ initialized: false, sourceState: { loading: false, error: 'Read failed' } });
  expect(host.querySelector('[role=alert]')?.textContent).toContain('Read failed');
  expect(host.querySelector('[role=switch]')).toBeNull();
  expect(host.textContent).toContain('Search services');
});

it('saves the SauceNAO key separately from automatic search', () => {
  const props = render({ credentialExpanded: { SAUCENAO: true, E621: false, DANBOORU: false } });
  const input = host.querySelector<HTMLInputElement>('#cred-saucenao-apikey')!;
  expect(input.type).toBe('password');
  act(() => button('Save').click());
  expect(props.saveCredential).toHaveBeenCalledWith('SAUCENAO');
  expect(props.setAutomatic).not.toHaveBeenCalled();
});

it('removes a saved key without exposing a password field', () => {
  const props = render({ saucenaoReady: true });
  expect(host.querySelector('[type=password]')).toBeNull();
  act(() => button('Remove key').click());
  expect(props.logoutCredential).toHaveBeenCalledWith('SAUCENAO');
});
