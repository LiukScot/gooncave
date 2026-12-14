// @vitest-environment happy-dom

import { act, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { SettingsSubpage } from './SettingsSubpage';

vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, to }: { children: ReactNode; to: string }) => <a href={to}>{children}</a>
}));
vi.mock('@/features/shell/OfflineChip', () => ({ OfflineChip: () => null }));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it.each([
  [undefined, '/app/settings', 'Back to Settings'],
  ['accounts', '/app/settings/accounts', 'Back to Accounts'],
  ['add-site', '/app/settings/accounts/add', 'Back to Add a site']
] as const)('leads back from %s to the page above it', (back, href, label) => {
  const container = document.createElement('div');
  root = createRoot(container);
  act(() => root?.render(<SettingsSubpage title="Page" back={back}>body</SettingsSubpage>));
  const link = container.querySelector('a')!;
  expect([link.getAttribute('href'), link.textContent]).toEqual([href, label]);
});
