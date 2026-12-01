// @vitest-environment happy-dom

import { act, type ComponentProps } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { AddBooruSiteForm } from './BooruSiteForms';

import type { BooruDetectionResult } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const prefill = {
  name: 'Example',
  baseUrl: 'https://example.test',
  engine: 'danbooru',
  credentialSchema: 'username+apikey',
  supportsSessionCookie: false
} as const;

let root: ReturnType<typeof createRoot> | null = null;

const open = async (
  onDetect: () => Promise<BooruDetectionResult>,
  changes: Partial<ComponentProps<typeof AddBooruSiteForm>> = {}
) => {
  const container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () =>
    root?.render(
      <AddBooruSiteForm
        onCreate={async () => undefined}
        onDetect={onDetect}
        prefill={prefill}
        {...changes}
      />
    )
  );
};

const field = (id: string) => document.getElementById(id);
const submit = () => document.querySelector<HTMLButtonElement>('button[type="submit"]')!;

const typeUrl = (url: string) =>
  act(async () => {
    const input = field('booru-url') as HTMLInputElement;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, url);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });

const found: BooruDetectionResult = {
  engine: 'danbooru',
  confidence: 'probe',
  credentialSchema: 'username+apikey',
  defaultCapabilities: null,
  supportsSessionCookie: false,
  sample: null,
  attempts: []
};

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = '';
  vi.useRealTimers();
});

it('asks for the preset credentials until detection finds another engine', async () => {
  await open(async () => ({
    engine: 'sankaku',
    confidence: 'probe',
    credentialSchema: 'none',
    defaultCapabilities: null,
    supportsSessionCookie: true,
    sample: null,
    attempts: []
  }));
  expect(field('booru-detected-username')).not.toBeNull();
  expect(field('booru-detected-api-key')).not.toBeNull();
  expect(field('booru-detected-session-cookie')).toBeNull();

  await act(() => vi.advanceTimersByTimeAsync(600));

  expect(field('booru-detected-username')).toBeNull();
  expect(field('booru-detected-api-key')).toBeNull();
  expect(field('booru-detected-session-cookie')).not.toBeNull();
});

it('keeps the preset engine and lists what was tried when the site is unreachable', async () => {
  await open(async () => ({
    error: 'unreachable',
    message: 'Connection refused.',
    attempts: [{ engine: 'danbooru', status: 'http-error', httpStatus: 503 }]
  }));
  await act(() => vi.advanceTimersByTimeAsync(600));

  expect(document.body.textContent).toContain('Site unreachable. Connection refused.');
  expect(document.querySelector('tbody')?.textContent).toContain('503');
  expect(field('booru-detected-api-key')).not.toBeNull();
  expect(submit().disabled).toBe(false);
});

it('recognizes a site again after a typo in its address is corrected', async () => {
  await open(async () => found, { prefill: null });
  await typeUrl('https://example.test');
  await act(() => vi.advanceTimersByTimeAsync(600));
  expect(submit().disabled).toBe(false);

  await typeUrl('https://example.testx');
  await typeUrl('https://example.test');
  await act(() => vi.advanceTimersByTimeAsync(600));
  expect(submit().disabled).toBe(false);
});

it('ignores what is found for a site that was already added', async () => {
  let answer!: (result: BooruDetectionResult) => void;
  const onCreate = vi.fn(async () => undefined);
  await open(() => new Promise((resolve) => { answer = resolve; }), { onCreate });
  await act(() => vi.advanceTimersByTimeAsync(600));
  await act(async () => {
    submit().click();
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(onCreate).toHaveBeenCalledOnce();

  await act(async () => answer(found));
  expect(document.body.textContent).not.toContain('Detected');
  expect(document.body.textContent).not.toContain('Detecting');
  expect(submit().disabled).toBe(true);
});
