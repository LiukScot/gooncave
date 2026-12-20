// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { toast } from 'sonner';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { BlacklistSettings } from './BlacklistSettings';

const state = vi.hoisted(() => ({
  tags: [] as string[],
  mutateAsync: vi.fn(),
  mutate: vi.fn()
}));

vi.mock('sonner', () => ({ toast: { success: vi.fn(), error: vi.fn(), dismiss: vi.fn() } }));
vi.mock('@/features/library/TagSearchInput', () => ({
  TagSearchInput: ({ id, value, onChange }: { id: string; value: string; onChange: (next: string) => void }) => (
    <input id={id} value={value} onChange={(event) => onChange(event.target.value)} />
  )
}));
vi.mock('@/hooks/settings', () => ({
  useBlacklistSettings: () => ({
    tags: state.tags,
    applyToExplore: true,
    applyToSubscriptions: true,
    applyToGallery: false,
    loaded: true
  }),
  useUpdateBlacklistSettings: () => ({
    mutateAsync: state.mutateAsync,
    mutate: state.mutate,
    isPending: false,
    error: null
  })
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;
let host: HTMLDivElement;

const render = () => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<BlacklistSettings />));
};

const type = (value: string) => {
  const input = host.querySelector<HTMLInputElement>('#blacklist-new-tag')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
  act(() => {
    setter.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
};

const button = (name: string) =>
  [...host.querySelectorAll('button')].find(
    (candidate) => candidate.textContent === name || candidate.getAttribute('aria-label') === name
  )!;

beforeEach(() => {
  state.tags = ['gore', 'scat'];
  state.mutateAsync.mockReset().mockResolvedValue({});
  vi.mocked(toast.success).mockClear();
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
});

it('shows each hidden tag as a pill with a count, like subscriptions', () => {
  render();
  const group = host.querySelector('section[aria-label="Hidden tags"]')!;
  expect(group.querySelector('h3')?.textContent).toBe('Hidden tags · 2');
  expect([...group.querySelectorAll('.subscription-pill .subscription-item-title')].map((pill) => pill.textContent)).toEqual([
    'gore',
    'scat'
  ]);
});

it('adds every new tag of a pasted list and skips those already hidden', async () => {
  render();
  type('Scat, big wolf');
  await act(async () => button('Hide').click());
  expect(state.mutateAsync).toHaveBeenCalledWith({ tags: ['gore', 'scat', 'big', 'wolf'] });
  expect(host.querySelector<HTMLInputElement>('#blacklist-new-tag')!.value).toBe('');
});

it('says a tag is already hidden instead of saving it again', () => {
  render();
  type('gore');
  const hidden = button('Hidden');
  expect(hidden.disabled).toBe(true);
});

it('keeps the typed text when the save fails', async () => {
  state.mutateAsync.mockRejectedValue(new Error('offline'));
  render();
  type('wolf');
  await act(async () => button('Hide').click());
  expect(host.querySelector<HTMLInputElement>('#blacklist-new-tag')!.value).toBe('wolf');
});

it('removes a tag and offers an Undo that puts the list back', async () => {
  render();
  await act(async () => button('Show gore again').click());
  expect(state.mutateAsync).toHaveBeenCalledWith({ tags: ['scat'] });
  const [message, options] = vi.mocked(toast.success).mock.calls[0]!;
  expect(message).toBe('“gore” is shown again');
  await act(async () => (options as unknown as { action: { onClick: () => void } }).action.onClick());
  expect(state.mutateAsync).toHaveBeenLastCalledWith({ tags: ['gore', 'scat'] });
});

it('keeps a later removal when the Undo of an earlier one is pressed', async () => {
  render();
  await act(async () => button('Show gore again').click());
  const [, options] = vi.mocked(toast.success).mock.calls[0]!;
  // The saved list comes back from the core without gore, then scat is removed too.
  state.tags = ['scat'];
  act(() => root!.render(<BlacklistSettings />));
  await act(async () => button('Show scat again').click());
  state.tags = [];
  act(() => root!.render(<BlacklistSettings />));
  await act(async () => (options as unknown as { action: { onClick: () => void } }).action.onClick());
  expect(state.mutateAsync).toHaveBeenLastCalledWith({ tags: ['gore'] });
});

it('keeps a later removal still saving when the Undo of an earlier one is pressed', async () => {
  render();
  await act(async () => button('Show gore again').click());
  const [, options] = vi.mocked(toast.success).mock.calls[0]!;
  state.tags = ['scat'];
  act(() => root!.render(<BlacklistSettings />));
  state.mutateAsync.mockReturnValueOnce(new Promise(() => {}));
  act(() => button('Show scat again').click());
  // A mutation renders the list again as soon as it starts, with the tags still saved.
  act(() => root!.render(<BlacklistSettings />));
  await act(async () => (options as unknown as { action: { onClick: () => void } }).action.onClick());
  expect(state.mutateAsync).toHaveBeenLastCalledWith({ tags: ['gore'] });
});

it('keeps both removals when the second starts before the first is saved', async () => {
  render();
  state.mutateAsync.mockReturnValueOnce(new Promise(() => {}));
  act(() => button('Show gore again').click());
  act(() => root!.render(<BlacklistSettings />));
  await act(async () => button('Show scat again').click());
  expect(state.mutateAsync).toHaveBeenLastCalledWith({ tags: [] });
});

it('forgets a removal that could not be saved', async () => {
  render();
  state.mutateAsync.mockRejectedValueOnce(new Error('Offline.'));
  await act(async () => button('Show gore again').click());
  await act(async () => button('Show scat again').click());
  expect(state.mutateAsync).toHaveBeenLastCalledWith({ tags: ['gore'] });
});

it('says nothing is hidden when the list is empty', () => {
  state.tags = [];
  render();
  expect(host.querySelector('section[aria-label="Hidden tags"]')).toBeNull();
  expect(host.textContent).toContain('Nothing hidden yet.');
});

it('shows the remove buttons only while editing', () => {
  render();
  const group = host.querySelector('section[aria-label="Hidden tags"]')!;
  expect(group.classList.contains('is-editing')).toBe(false);
  act(() => button('Edit hidden tags').click());
  expect(group.classList.contains('is-editing')).toBe(true);
  expect(button('Done editing hidden tags').getAttribute('aria-pressed')).toBe('true');
});

it('swaps the pills for the list as text and back, without the remove buttons', () => {
  render();
  act(() => button('Show as text').click());
  const group = host.querySelector('section[aria-label="Hidden tags"]')!;
  expect(group.querySelector('.subscription-pill')).toBeNull();
  expect(group.querySelector<HTMLTextAreaElement>('#blacklist-tags')!.value).toBe('gore\nscat');
  expect(group.querySelector('[aria-label="Edit hidden tags"]')).toBeNull();
  act(() => button('Show as pills').click());
  expect(group.querySelectorAll('.subscription-pill')).toHaveLength(2);
  expect(group.querySelector('textarea')).toBeNull();
});

it('saves the list edited as text, split like a pasted list', async () => {
  render();
  act(() => button('Show as text').click());
  const area = host.querySelector<HTMLTextAreaElement>('#blacklist-tags')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
  act(() => {
    setter.call(area, 'gore\nwolf, fox');
    area.dispatchEvent(new Event('input', { bubbles: true }));
  });
  expect(host.textContent).toContain('Unsaved changes');
  await act(async () => button('Save list').click());
  expect(state.mutateAsync).toHaveBeenCalledWith({ tags: ['gore', 'wolf', 'fox'] });
});

it('turns the blacklist on for the Library', () => {
  render();
  act(() => button('Library').click());
  expect(state.mutate).toHaveBeenCalledWith({ applyToGallery: true });
});
