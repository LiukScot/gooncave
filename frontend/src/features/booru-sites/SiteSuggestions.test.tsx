// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { SUGGESTION_PRESETS } from './BooruSitesPanelText';
import { SiteSuggestions } from './SiteSuggestions';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

it('picks a suggested site, blocks the one already being added, and offers a custom one', () => {
  const onPick = vi.fn();
  const onCustom = vi.fn();
  const busy = SUGGESTION_PRESETS[0];
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() =>
    root?.render(
      <SiteSuggestions presets={SUGGESTION_PRESETS} busyEngine={busy.engine} onPick={onPick} onCustom={onCustom} />
    )
  );
  const buttons = [...document.querySelectorAll('button')];
  expect(buttons).toHaveLength(SUGGESTION_PRESETS.length + 1);
  expect(buttons[0].disabled).toBe(true);
  const free = SUGGESTION_PRESETS.findIndex((preset) => preset.engine !== busy.engine);
  act(() => buttons[free].click());
  expect(onPick).toHaveBeenCalledWith(SUGGESTION_PRESETS[free]);
  act(() => buttons.at(-1)!.click());
  expect(onCustom).toHaveBeenCalledTimes(1);
});
