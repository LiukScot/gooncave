// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { SettingsMenu } from './SettingsMenu';

const platform = vi.hoisted(() => ({ ios: false }));
vi.mock('@/lib/platform', () => ({ isIos: () => platform.ios }));
vi.mock('@/hooks/appUpdate', () => ({ useAppUpdate: () => ({ data: undefined }) }));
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
