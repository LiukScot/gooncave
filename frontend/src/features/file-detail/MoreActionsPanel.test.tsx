// @vitest-environment happy-dom

import { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it } from 'vitest';

import { MoreActionsPanel } from './MoreActionsPanel';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

function Panel({ item }: { item: string }) {
  const [open, setOpen] = useState(false);
  return (
    <MoreActionsPanel item={item} open={open} setOpen={setOpen} title="Actions">
      <button type="button">Share</button>
    </MoreActionsPanel>
  );
}

it('closes when the detail moves to another picture', async () => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root?.render(<Panel item="a" />));
  await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="More actions"]')?.click());
  expect(document.querySelector('.more-actions-menu')).not.toBeNull();
  await act(async () => root?.render(<Panel item="a" />));
  expect(document.querySelector('.more-actions-menu'), 'the same picture keeps it open').not.toBeNull();
  await act(async () => root?.render(<Panel item="b" />));
  expect(document.querySelector('.more-actions-menu')).toBeNull();
});
