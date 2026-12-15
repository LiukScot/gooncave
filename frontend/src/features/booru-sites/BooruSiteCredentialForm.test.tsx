// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';

import { BooruSiteCredentialForm } from './BooruSiteCredentialForm';

import type { BooruSite } from '@/api';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it('tests credentials immediately after a successful save', async () => {
  const onTest = vi.fn(async () => undefined);
  const site = {
    id: 'site',
    name: 'Site',
    engine: 'danbooru',
    username: 'demo',
    hasApiKey: false,
    hasSessionCookie: false,
    engineSupportsSessionCookie: false
  } as BooruSite;
  const onSave = vi.fn(async () => site);
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <BooruSiteCredentialForm
        site={site}
        schema="username+apikey"
        loading={false}
        onSave={onSave}
        onTest={onTest}
      />
    );
  });

  await act(async () => {
    container.querySelector('form')?.dispatchEvent(
      new Event('submit', { bubbles: true, cancelable: true })
    );
  });

  expect(onSave).toHaveBeenCalledOnce();
  expect(onTest).toHaveBeenCalledOnce();
});

it('keeps mobile credential help outside the input label', async () => {
  const site = {
    id: 'site',
    name: 'Site',
    engine: 'gelbooru',
    username: null,
    hasApiKey: false,
    hasSessionCookie: false,
    engineSupportsSessionCookie: true
  } as BooruSite;
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <BooruSiteCredentialForm
        site={site}
        schema="none"
        loading={false}
        onSave={vi.fn(async () => site)}
        onTest={vi.fn()}
      />
    );
  });

  expect(
    container.querySelector('label[for] .favorites-help-mobile')
  ).toBeNull();
  expect(container.querySelector('.favorites-help-mobile')).toBeInstanceOf(
    HTMLButtonElement
  );
});

it('replaces FurAffinity cookie fields with sign-in where the app can open its window', async () => {
  const site = { id: 'site', name: 'FurAffinity', engine: 'furaffinity', username: null,
    hasApiKey: false, hasSessionCookie: false, engineSupportsSessionCookie: true } as BooruSite;
  const container = document.createElement('div');
  root = createRoot(container);
  const render = (signInAvailable: boolean) =>
    act(async () => {
      root?.render(<BooruSiteCredentialForm site={site} schema="username+session-cookie"
        loading={false} signInAvailable={signInAvailable}
        onSave={vi.fn(async () => site)} onTest={vi.fn()} />);
    });

  await render(false);
  expect(container.querySelector('input[type="password"]')).not.toBeNull();
  expect(container.textContent).toContain('Unofficial FurAffinity integration');

  await render(true);
  expect(container.querySelector('input')).toBeNull();
  expect(container.textContent).not.toContain('Save and check');
});

it('leaves the Rule34 cookie to the sign-in window and says what each field allows', async () => {
  const site = { id: 'site', name: 'Rule34', engine: 'gelbooru', username: null,
    hasApiKey: false, hasSessionCookie: false, engineSupportsSessionCookie: true,
    browserSignIn: 'Rule34' } as BooruSite;
  const container = document.createElement('div');
  const render = (signInAvailable: boolean) =>
    act(async () => {
      root?.render(<BooruSiteCredentialForm site={site} schema="userid+apikey"
        loading={false} signInAvailable={signInAvailable}
        onSave={vi.fn(async () => site)} onTest={vi.fn()} />);
    });
  const hint = (id: string) =>
    document.getElementById(container.querySelector(`#${id}`)!.getAttribute('aria-describedby')!)?.textContent;

  document.body.append(container);
  root = createRoot(container);
  await render(false);
  expect(container.textContent).toContain('Session cookie');
  expect(hint('site-site-session-cookie')).toBe('Lets GoonCave add and remove favorites.');
  expect(hint('site-site-api-key')).toBe('Lets GoonCave search and read your favorites.');
  expect(hint('site-site-username')).toContain('user_id=');

  await render(true);
  expect(container.textContent).not.toContain('Session cookie');
  expect(container.querySelector('#site-site-api-key')).not.toBeNull();
  expect(container.querySelector('[aria-label*="API Access Credentials"]')).not.toBeNull();
});

it('keeps the clear buttons outside the labels and names what each clears', async () => {
  const site = { id: 'site', name: 'FurAffinity', engine: 'furaffinity', username: 'me',
    hasApiKey: false, hasSessionCookie: true, engineSupportsSessionCookie: true } as BooruSite;
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(<BooruSiteCredentialForm site={site} schema="username+session-cookie"
      loading={false}
      onSave={vi.fn(async () => site)} onTest={vi.fn()} />);
  });
  // A button inside a label for an input is a second control the label names.
  expect(container.querySelector('label[for] button')).toBeNull();
  const clears = Array.from(container.querySelectorAll('button'))
    .filter((button) => button.textContent?.trim() === 'clear');
  expect(clears.length).toBeGreaterThan(0);
  for (const button of clears) {
    expect(button.getAttribute('aria-label')).toBe('Clear the saved cookies a and b');
  }
});

it.each([
  ['a', 'b'],
  ['b', 'a']
])('asks for the other cookie when only cookie %s is entered', async (entered, missing) => {
  const site = { id: 'site', name: 'FurAffinity', engine: 'furaffinity', username: 'me',
    hasApiKey: false, hasSessionCookie: false, engineSupportsSessionCookie: true } as BooruSite;
  const onSave = vi.fn(async () => site);
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(<BooruSiteCredentialForm site={site} schema="username+session-cookie"
      loading={false}
      onSave={onSave} onTest={vi.fn()} />);
  });
  const field = (name: string) =>
    container.querySelector<HTMLInputElement>(`#site-site-cookie-${name}`)!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(field(entered), 'value');
    field(entered).dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act(async () => {
    container.querySelector('form')?.dispatchEvent(
      new Event('submit', { bubbles: true, cancelable: true })
    );
  });

  expect(field(missing).parentElement?.textContent).toContain('must be entered together');
  expect(field(entered).parentElement?.textContent).not.toContain('must be entered together');
  expect(onSave).not.toHaveBeenCalled();
});

it.each([
  ['furaffinity', 'username+session-cookie', 2],
  ['gelbooru', 'userid+apikey', 1]
])('clears only the saved cookie of a %s site', async (engine, schema, count) => {
  const site = { id: 'site', name: 'Site', engine, username: 'me',
    hasApiKey: false, hasSessionCookie: true, engineSupportsSessionCookie: true } as BooruSite;
  const onSave = vi.fn(async () => site);
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(<BooruSiteCredentialForm site={site} schema={schema as 'userid+apikey'}
      loading={false}
      onSave={onSave} onTest={vi.fn()} />);
  });
  const clears = Array.from(container.querySelectorAll('button'))
    .filter((button) => button.textContent?.trim() === 'clear');
  expect(clears).toHaveLength(count);
  for (const button of clears) await act(async () => button.click());

  expect(onSave.mock.calls).toEqual(clears.map(() => [{ sessionCookie: null }]));
});

it('stops quietly when a save fails, since the page shows the error', async () => {
  const site = { id: 'site', name: 'Site', engine: 'danbooru', username: 'me',
    hasApiKey: true, hasSessionCookie: false, engineSupportsSessionCookie: false } as BooruSite;
  const onSave = vi.fn(async (): Promise<BooruSite> => {
    throw new Error('offline');
  });
  const onTest = vi.fn(async () => undefined);
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(<BooruSiteCredentialForm site={site} schema="username+apikey" loading={false} onSave={onSave} onTest={onTest} />);
  });
  const clear = Array.from(container.querySelectorAll('button')).find((button) => button.textContent?.trim() === 'clear')!;
  await act(async () => clear.click());
  await act(async () => container.querySelector('form')!.requestSubmit());
  expect(onSave).toHaveBeenCalledTimes(2);
  expect(onTest).not.toHaveBeenCalled();
});

it('clears only the secret asked for', async () => {
  const site = {
    id: 'site',
    name: 'Site',
    engine: 'danbooru',
    username: 'demo',
    hasApiKey: true,
    hasSessionCookie: false,
    engineSupportsSessionCookie: false
  } as BooruSite;
  const onSave = vi.fn(async () => site);
  const onTest = vi.fn(async () => undefined);
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <BooruSiteCredentialForm
        site={site}
        schema="username+apikey"
        loading={false}
        onSave={onSave}
        onTest={onTest}
      />
    );
  });
  const click = (name: string) =>
    act(() =>
      [...container.querySelectorAll('button')]
        .find((button) => button.textContent === name || button.getAttribute('aria-label')?.startsWith(name))!
        .click()
    );

  await click('Clear the saved');

  expect(onSave).toHaveBeenCalledWith({ apiKey: null });
  expect(onTest).not.toHaveBeenCalled();
});
