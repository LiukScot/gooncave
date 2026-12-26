// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { useUpdateNoticeStore } from '../app-update/updateNoticeStore';

import { SettingsMenu } from './SettingsMenu';

const platform = vi.hoisted(() => ({ ios: false, newer: false }));
vi.mock('@/lib/platform', () => ({ isIos: () => platform.ios }));
vi.mock('@/hooks/appUpdate', () => ({ useAppUpdate: () => ({ data: platform.newer ? { newer: true, latest: '2.12.0', current: '2.11.1' } : undefined }), versionName: (tag: string) => tag }));
vi.mock('@/features/shell/PageTitle', () => ({ PageTitle: () => null }));
vi.mock('@tanstack/react-router', () => ({
  Link: ({ to, children, className }: { to: string; children: React.ReactNode; className?: string }) => (
    <a href={to} className={className}>{children}</a>
  )
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  platform.newer = false;
  useUpdateNoticeStore.setState({ notesOpen: false, closedVersion: null });
  document.body.innerHTML = '';
});

const links = () => {
  const host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<SettingsMenu />));
  return [...host.querySelectorAll('a')].map((link) => link.getAttribute('href'));
};

it('lists Shortcuts on a computer', () => {
  platform.ios = false;
  expect(links()).toContain('/app/settings/shortcuts');
});

it('leaves Shortcuts out on an iPhone, which has no keyboard', () => {
  platform.ios = true;
  const shown = links();
  expect(shown).not.toContain('/app/settings/shortcuts');
  expect(shown).toContain('/app/settings/appearance');
});

it('opens release notes from Settings even after dismissing the card', () => {
  platform.newer = true;
  useUpdateNoticeStore.setState({ closedVersion: '2.12.0' });
  links();
  act(() => document.querySelector('button')?.click());
  expect(useUpdateNoticeStore.getState().notesOpen).toBe(true);
});

it.each([false, true])('links to support and credits from Settings (iOS %s)', (ios) => {
  platform.ios = ios;
  const shown = links();
  expect(shown.slice(-4)).toEqual([
    '/app/settings/report',
    'https://lu-scot.github.io/gooncave/support.html',
    'https://www.instagram.com/laskystar/',
    'https://github.com/clynamic/e1547'
  ]);
  const donate = document.querySelector('footer a:first-child');
  expect(donate?.textContent).toContain('Donate');
  expect(donate?.getAttribute('rel')).toContain('noreferrer');
});
