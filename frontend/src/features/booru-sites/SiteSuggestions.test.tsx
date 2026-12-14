// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { SUGGESTION_PRESETS } from './BooruSitesPanelText';
import { SiteSuggestions } from './SiteSuggestions';

import type { BooruEngineCatalog } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const engines = [
  {
    type: 'e621',
    defaultCapabilities: { favorites: true, vote: true },
    supportedExploreSorts: ['new', 'hot', 'popular'],
    supportsExploreTagSearch: true,
    supportsRelations: true,
    supportsPools: true
  },
  {
    type: 'furaffinity',
    defaultCapabilities: { favorites: true, vote: false },
    supportedExploreSorts: ['new'],
    supportsExploreTagSearch: false,
    supportsRelations: false,
    supportsPools: false
  }
] as unknown as BooruEngineCatalog['engines'];

it('names what each suggested site can do', () => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() =>
    root?.render(
      <SiteSuggestions presets={SUGGESTION_PRESETS} engines={engines} onPick={vi.fn()} />
    )
  );
  const card = (name: string) =>
    [...document.querySelectorAll('button')].find((button) => button.textContent?.includes(name))!.textContent;
  expect(card('e621')).toContain('Favorites · Tag search · Hot · Popular · Vote · Relations · Pools');
  expect(card('FurAffinity')).toMatch(/Favorites$/);
});

it('picks a suggested site', () => {
  const onPick = vi.fn();
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(<SiteSuggestions presets={SUGGESTION_PRESETS} engines={engines} onPick={onPick} />));
  const buttons = [...document.querySelectorAll('button')];
  expect(buttons).toHaveLength(SUGGESTION_PRESETS.length);
  act(() => buttons[1].click());
  expect(onPick).toHaveBeenCalledWith(SUGGESTION_PRESETS[1]);
});
