// @vitest-environment happy-dom

import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { BooruSiteCredentialForm, signInText } from './BooruSiteCredentialForm';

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
        testing={false}
        onSave={onSave}
        onTest={onTest}
        onClearTags={vi.fn()}
        onDelete={vi.fn()}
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
        testing={false}
        onSave={vi.fn(async () => site)}
        onTest={vi.fn()}
        onClearTags={vi.fn()}
        onDelete={vi.fn()}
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

it('keeps tag refresh visible but disabled when the core cannot run it', async () => {
  const site = { id: 'site', name: 'Site', engine: 'danbooru', username: null,
    hasApiKey: false, hasSessionCookie: false, engineSupportsSessionCookie: false } as BooruSite;
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(<BooruSiteCredentialForm site={site} schema="username+apikey"
      loading={false} testing={false} tagRefreshAvailable={false}
      onSave={vi.fn(async () => site)} onTest={vi.fn()} onClearTags={vi.fn()} onDelete={vi.fn()} />);
  });
  const button = Array.from(container.querySelectorAll('button')).find(button => button.textContent?.trim() === 'Re-fetch tags');
  expect(button?.disabled).toBe(true);
  expect(button?.title).toContain('not available');
});

it('replaces FurAffinity cookie fields with sign-in where the app can open its window', async () => {
  const site = { id: 'site', name: 'FurAffinity', engine: 'furaffinity', username: null,
    hasApiKey: false, hasSessionCookie: false, engineSupportsSessionCookie: true } as BooruSite;
  const onSignIn = vi.fn(async () => undefined);
  const container = document.createElement('div');
  root = createRoot(container);
  const render = (signIn?: () => Promise<void>) =>
    act(async () => {
      root?.render(<BooruSiteCredentialForm site={site} schema="username+session-cookie"
        loading={false} testing={false} onSignIn={signIn}
        onSave={vi.fn(async () => site)} onTest={vi.fn()} onClearTags={vi.fn()} onDelete={vi.fn()} />);
    });
  const signInButton = () => Array.from(container.querySelectorAll('button'))
    .find(button => button.textContent?.trim() === 'Sign in to FurAffinity');

  await render();
  expect(signInButton()).toBeUndefined();
  expect(container.querySelector('input[type="password"]')).not.toBeNull();

  await render(onSignIn);
  expect(container.querySelector('input')).toBeNull();
  expect(container.textContent).not.toContain('Save credentials');
  expect(container.textContent).toContain('Not signed in');
  await act(async () => signInButton()?.click());
  expect(onSignIn).toHaveBeenCalledOnce();
});

it('signs in to Rule34 in place of its cookie field and explains where the API key is', async () => {
  const site = { id: 'site', name: 'Rule34', engine: 'gelbooru', username: null,
    hasApiKey: false, hasSessionCookie: false, engineSupportsSessionCookie: true,
    browserSignIn: 'Rule34' } as BooruSite;
  const onSignIn = vi.fn(async () => undefined);
  const container = document.createElement('div');
  root = createRoot(container);
  const render = (signIn?: () => Promise<void>) =>
    act(async () => {
      root?.render(<BooruSiteCredentialForm site={site} schema="userid+apikey"
        loading={false} testing={false} onSignIn={signIn}
        onSave={vi.fn(async () => site)} onTest={vi.fn()} onClearTags={vi.fn()} onDelete={vi.fn()} />);
    });
  const signInButton = () => Array.from(container.querySelectorAll('button'))
    .find(button => button.textContent?.trim() === 'Sign in to Rule34');

  await render();
  expect(signInButton()).toBeUndefined();
  expect(container.textContent).toContain('Session cookie');

  await render(onSignIn);
  expect(container.textContent).not.toContain('Session cookie');
  expect(container.querySelector('#site-site-username')).not.toBeNull();
  expect(container.querySelector('#site-site-api-key')).not.toBeNull();
  expect(container.querySelector('[aria-label*="API Access Credentials"]')).not.toBeNull();
  await act(async () => signInButton()?.click());
  expect(onSignIn).toHaveBeenCalledOnce();
});

it('keeps the clear buttons outside the labels and names what each clears', async () => {
  const site = { id: 'site', name: 'FurAffinity', engine: 'furaffinity', username: 'me',
    hasApiKey: false, hasSessionCookie: true, engineSupportsSessionCookie: true } as BooruSite;
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(<BooruSiteCredentialForm site={site} schema="username+session-cookie"
      loading={false} testing={false}
      onSave={vi.fn(async () => site)} onTest={vi.fn()} onClearTags={vi.fn()} onDelete={vi.fn()} />);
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
      loading={false} testing={false}
      onSave={onSave} onTest={vi.fn()} onClearTags={vi.fn()} onDelete={vi.fn()} />);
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
      loading={false} testing={false}
      onSave={onSave} onTest={vi.fn()} onClearTags={vi.fn()} onDelete={vi.fn()} />);
  });
  const clears = Array.from(container.querySelectorAll('button'))
    .filter((button) => button.textContent?.trim() === 'clear');
  expect(clears).toHaveLength(count);
  for (const button of clears) await act(async () => button.click());

  expect(onSave.mock.calls).toEqual(clears.map(() => [{ sessionCookie: null }]));
});

it('sends each action of the row and clears only the secret asked for', async () => {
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
  const onClearTags = vi.fn();
  const onDelete = vi.fn();
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <BooruSiteCredentialForm
        site={site}
        schema="username+apikey"
        loading={false}
        testing={false}
        onSave={onSave}
        onTest={onTest}
        onClearTags={onClearTags}
        onDelete={onDelete}
      />
    );
  });
  const click = (name: string) =>
    act(() =>
      [...container.querySelectorAll('button')]
        .find((button) => button.textContent === name || button.getAttribute('aria-label')?.startsWith(name))!
        .click()
    );

  await click('Test');
  await click('Re-fetch tags');
  await click('Delete site');
  await click('Clear the saved');

  expect(onTest).toHaveBeenCalledOnce();
  expect(onClearTags).toHaveBeenCalledOnce();
  expect(onDelete).toHaveBeenCalledOnce();
  expect(onSave).toHaveBeenCalledWith({ apiKey: null });
});

describe('signInText', () => {
  const site = { hasSessionCookie: false, username: null, browserSignIn: null, name: 'FurAffinity' };

  it('offers the first sign-in by the site name the window shows', () => {
    expect(signInText(site, false)).toEqual({ status: 'Not signed in', action: 'Sign in to FurAffinity' });
    expect(signInText({ ...site, browserSignIn: 'Rule34' }, false).action).toBe('Sign in to Rule34');
  });

  it('names the signed-in account and offers to sign in again', () => {
    expect(signInText({ ...site, hasSessionCookie: true, username: 'demo' }, false)).toEqual({
      status: 'Signed in as demo',
      action: 'Sign in again'
    });
    expect(signInText({ ...site, hasSessionCookie: true }, false).status).toBe('Signed in');
  });

  it('says it is waiting while the window is open', () => {
    expect(signInText(site, true).action).toBe('Waiting for sign-in…');
  });
});
