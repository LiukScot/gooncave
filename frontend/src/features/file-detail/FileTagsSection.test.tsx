// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { FileTagsSection, type FileTagsSectionProps } from './FileTagsSection';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.replaceChildren();
});

const render = (overrides: Partial<FileTagsSectionProps> = {}) => {
  const props: FileTagsSectionProps = {
    active: true,
    groups: [],
    sourceSummary: '',
    implied: [],
    editing: false,
    loading: false,
    refreshStatus: null,
    manualTagInput: 'blue_sky',
    manualTagCategory: 'general',
    onManualTagInputChange: vi.fn(),
    onManualTagCategoryChange: vi.fn(),
    onAddManualTag: vi.fn(),
    onToggleEditing: vi.fn(),
    onRefresh: vi.fn(),
    onRemoveTag: vi.fn(),
    onSelectTag: vi.fn(),
    ...overrides
  };
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  act(() => root?.render(
    <QueryClientProvider client={new QueryClient()}>
      <FileTagsSection {...props} />
    </QueryClientProvider>
  ));
  return props;
};

const tagInput = () => document.querySelector<HTMLInputElement>('input[name="manual-tag"]');

it('adds the typed tag on Enter', () => {
  const props = render();
  act(() => {
    tagInput()?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  });
  expect(props.onAddManualTag).toHaveBeenCalledTimes(1);
});

it('says a refresh is queued, then that the tags were updated', () => {
  render({ loading: true, refreshStatus: 'queued' });
  expect(document.body.textContent).toContain('Tag refresh queued…');
  expect(document.querySelector<HTMLButtonElement>('[aria-label="Refresh tags"]')?.disabled).toBe(true);
  act(() => root?.unmount());
  render({ loading: false, refreshStatus: 'done' });
  expect(document.body.textContent).toContain('Tags updated.');
});

it('keeps a neighbour sliding in empty: no typed tag, no progress, no editing', () => {
  render({ active: false, loading: true, editing: true, refreshStatus: 'queued' });
  expect(tagInput()?.value).toBe('');
  expect(document.body.textContent).not.toContain('queued');
  expect(document.querySelector('[aria-label="Done editing tags"]')?.getAttribute('aria-pressed')).toBe('false');
});
