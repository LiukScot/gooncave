// @vitest-environment happy-dom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { toast } from 'sonner';
import { afterEach, expect, it, vi } from 'vitest';

import { SubscriptionsSettings } from './SubscriptionsSettings';

vi.mock('sonner', () => ({ toast: { success: vi.fn(), error: vi.fn(), dismiss: vi.fn() } }));

vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, className }: { children: React.ReactNode; className?: string }) => (
    <a className={className}>{children}</a>
  ),
  useNavigate: () => vi.fn()
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let root: ReturnType<typeof createRoot> | null = null;

const waitFor = async (predicate: () => boolean) => {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    if (predicate()) return;
    await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
  }
  throw new Error('Condition was not met');
};

const render = async () => {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } }
  });
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <SubscriptionsSettings />
      </QueryClientProvider>
    );
  });
  return container;
};

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
});

it('shows a tag-save error as a toast and leaves the form alone', async () => {
  const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === 'PUT') {
      return new Response(JSON.stringify({ error: 'Invalid tag list' }), {
        status: 400,
        statusText: 'Bad Request'
      });
    }
    return new Response(
      JSON.stringify({
        tags: ['wolf'],
        artists: [],
        artistErrors: [
          { siteId: 'fa', siteName: 'FurAffinity', error: 'Session expired.' }
        ],
        targets: []
      }),
      { status: 200 }
    );
  });
  vi.stubGlobal('fetch', fetchMock);
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } }
  });
  const container = document.createElement('div');
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <QueryClientProvider client={queryClient}>
        <SubscriptionsSettings />
      </QueryClientProvider>
    );
  });
  await waitFor(() =>
    vi.mocked(toast.error).mock.calls.some(([message]) => String(message).includes('FurAffinity watchlist not synced'))
  );
  expect(container.textContent).not.toContain('watchlist');
  vi.mocked(toast.error).mockClear();

  const showText = Array.from(container.querySelectorAll('button')).find(
    (button) => button.textContent === 'Show as text'
  );
  if (!showText) throw new Error('Show as text was not rendered');
  await act(async () => showText.click());
  expect(container.querySelector('[aria-label="Edit searches"]')).toBeNull();
  const textarea = container.querySelector('textarea');
  if (!textarea) throw new Error('Tag textarea was not rendered');
  await act(async () => {
    const setValue = Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      'value'
    )?.set;
    setValue?.call(textarea, 'red_fox');
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  });
  const save = Array.from(container.querySelectorAll('button')).find(
    (button) => button.textContent === 'Save searches'
  );
  if (!save) throw new Error('Save tags button was not rendered');
  await act(async () => save.click());
  await waitFor(() => vi.mocked(toast.error).mock.calls.length > 0);

  const searches = container.querySelector('section[aria-label="Searches"]');
  expect(searches?.querySelector('label[for="subscription-tags"]')?.textContent).toBe(
    'One search per row'
  );
  expect(vi.mocked(toast.error).mock.calls[0]?.[0]).toContain('Invalid tag list');
  expect(searches?.textContent).not.toContain('Invalid tag list');
  expect(fetchMock).toHaveBeenCalledWith(
    '/api/settings/subscriptions/tags',
    expect.objectContaining({ method: 'PUT' })
  );
});

it('removes only the search whose X was clicked, and lists followed pools', async () => {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === 'PUT') {
      return new Response(init.body as string, { status: 200 });
    }
    if (url.endsWith('/settings/subscriptions/pools')) {
      return new Response(
        JSON.stringify({
          pools: [
            {
              siteId: 'e6',
              siteName: 'e621',
              poolId: '7',
              name: 'Fox Comic',
              postCount: 12,
              coverUrl: null
            }
          ]
        }),
        { status: 200 }
      );
    }
    return new Response(
      JSON.stringify({
        tags: ['red fox', 'wolf'],
        artists: ['rukis'],
        artistErrors: [],
        targets: []
      }),
      { status: 200 }
    );
  });
  vi.stubGlobal('fetch', fetchMock);
  const container = await render();
  await waitFor(() => container.textContent?.includes('Fox Comic') ?? false);
  expect(container.textContent).toContain('e621 · 12 pages');
  const rowTitles = Array.from(container.querySelectorAll('.subscription-item-title')).map(
    (node) => node.textContent
  );
  expect(rowTitles).toEqual(['red fox', 'wolf', 'rukis', 'Fox Comic']);
  expect(container.querySelector('button[aria-label="Unfollow rukis"]')).not.toBeNull();

  const remove = container.querySelector<HTMLButtonElement>(
    'button[aria-label="Unsubscribe from red fox"]'
  );
  if (!remove) throw new Error('Remove button was not rendered');
  await act(async () => remove.click());

  const put = fetchMock.mock.calls.find(([, init]) => init?.method === 'PUT');
  expect(JSON.parse(put?.[1]?.body as string)).toEqual({ tags: ['wolf'] });
});

const setValue = (input: HTMLInputElement, value: string) => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, value);
  input.dispatchEvent(new Event('input', { bubbles: true }));
};

const subscriptionsFetch = () =>
  vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === 'POST') {
      return Response.json({ tags: ['red fox', 'wolf'], artists: ['rukis', 'nawka'] });
    }
    if (url.endsWith('/settings/subscriptions/pools')) {
      return Response.json({
        pools: [
          { siteId: 'e6', siteName: 'e621', poolId: '7', name: 'Fox Comic', postCount: 12, coverUrl: null }
        ]
      });
    }
    if (url.endsWith('/settings/subscriptions')) {
      return Response.json({
        tags: ['red fox', 'wolf'],
        artists: ['rukis', 'nawka'],
        siteHits: { 'red fox': ['e6'], wolf: ['e6', 'fa'], rukis: ['fa'] },
        artistErrors: [],
        targets: []
      });
    }
    if (url.endsWith('/booru-sites')) {
      return Response.json({
        sites: [
          { id: 'e6', name: 'e621', engine: 'e621', baseUrl: 'https://e621.net', enabled: true },
          { id: 'fa', name: 'FurAffinity', engine: 'furaffinity', baseUrl: 'https://www.furaffinity.net', enabled: true }
        ]
      });
    }
    return Response.json({ tags: [], suggestions: [] });
  });

it('subscribes from one input and shows the sites where each entry has results', async () => {
  const fetchMock = subscriptionsFetch();
  vi.stubGlobal('fetch', fetchMock);
  const container = await render();
  await waitFor(() => container.textContent?.includes('Fox Comic') ?? false);
  expect(container.querySelector('input[placeholder="Artist username"]')).toBeNull();
  await waitFor(() => container.querySelectorAll('.subscription-item [role="img"]').length > 0);
  const logos = (title: string) =>
    Array.from(
      Array.from(container.querySelectorAll('.subscription-item'))
        .find((row) => row.querySelector('.subscription-item-title')?.textContent === title)
        ?.querySelectorAll('[role="img"]') ?? []
    ).map((node) => node.getAttribute('aria-label'));
  expect(logos('red fox')).toEqual(['e621']);
  expect(logos('wolf')).toEqual(['e621', 'FurAffinity']);
  expect(logos('rukis')).toEqual(['FurAffinity']);
  expect(logos('nawka')).toEqual([]);

  const input = container.querySelector<HTMLInputElement>('#subscription-new-search');
  if (!input) throw new Error('Search input was not rendered');
  await act(async () => setValue(input, '  Newone  '));
  const subscribe = Array.from(container.querySelectorAll('button')).find(
    (button) => button.textContent === 'Subscribe'
  );
  expect(subscribe?.disabled).toBe(false);
  await act(async () => input.form?.requestSubmit());
  const post = fetchMock.mock.calls.find(([, init]) => init?.method === 'POST');
  expect(JSON.parse(post?.[1]?.body as string)).toEqual({ search: 'newone' });
  await waitFor(() => input.value === '');
});

it('keeps the typed search and says why when subscribing fails', async () => {
  const answers = subscriptionsFetch();
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) =>
    init?.method === 'POST'
      ? Response.json({ error: 'The search is too long.' }, { status: 400 })
      : answers(input, init)
  ));
  vi.mocked(toast.error).mockClear();
  const container = await render();
  const input = container.querySelector<HTMLInputElement>('#subscription-new-search');
  if (!input) throw new Error('Search input was not rendered');
  await act(async () => setValue(input, 'newone'));
  await act(async () => input.form?.requestSubmit());
  await waitFor(() => vi.mocked(toast.error).mock.calls.some(([message]) => String(message).includes('too long')));
  expect(input.value).toBe('newone');
});

it('filters the list by name and by site', async () => {
  vi.stubGlobal('fetch', subscriptionsFetch());
  const container = await render();
  await waitFor(() => container.textContent?.includes('Fox Comic') ?? false);
  const titles = () =>
    Array.from(container.querySelectorAll('.subscription-item-title')).map((n) => n.textContent);
  expect(titles()).toEqual(['red fox', 'wolf', 'rukis', 'nawka', 'Fox Comic']);

  await act(async () => document.querySelector<HTMLButtonElement>('.search-lens')?.click());
  const filter = document.querySelector<HTMLInputElement>('input[name="subscription-filter"]');
  if (!filter) throw new Error('Filter field was not rendered');
  await act(async () => setValue(filter, 'FOX'));
  expect(titles()).toEqual(['red fox', 'Fox Comic']);

  await waitFor(() => document.querySelectorAll('.panel-pills button').length === 2);
  const site = (label: string) =>
    Array.from(document.querySelectorAll<HTMLButtonElement>('.panel-pills button')).find(
      (button) => button.textContent === label
    );
  await act(async () => site('e621')?.click());
  expect(titles()).toEqual([]);
  await act(async () => site('e621')?.click());
  await act(async () => site('FurAffinity')?.click());
  expect(titles()).toEqual(['red fox', 'Fox Comic']);
  await act(async () => site('e621')?.click());
  expect(titles()).toEqual([]);
  expect(container.textContent).toContain('Nothing followed matches these filters.');

  await act(async () => site('e621')?.click());
  await act(async () => site('FurAffinity')?.click());
  await act(async () => setValue(filter, ''));
  expect(titles()).toEqual(['red fox', 'wolf', 'rukis', 'nawka', 'Fox Comic']);
});

it('shows a search that names one artist with the artists, and the rest as searches', async () => {
  const base = subscriptionsFetch();
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const response = await base(input, init);
      if (!String(input).endsWith('/settings/subscriptions')) return response;
      return Response.json({ ...(await response.json()), artistSearches: ['wolf'] });
    })
  );
  const container = await render();
  await waitFor(() => container.textContent?.includes('Fox Comic') ?? false);
  const block = (name: string) =>
    Array.from(container.querySelector(`section[aria-label="${name}"]`)?.querySelectorAll('.subscription-item-title') ?? []).map(
      (node) => node.textContent
    );
  expect(block('Searches')).toEqual(['red fox']);
  expect(block('Artists')).toEqual(['wolf', 'rukis', 'nawka']);
});

it('unfollows a pool and an artist with an Undo that follows them again', async () => {
  const fetchMock = subscriptionsFetch();
  vi.stubGlobal('fetch', fetchMock);
  vi.mocked(toast.success).mockClear();
  const container = await render();
  await waitFor(() => container.textContent?.includes('Fox Comic') ?? false);
  const click = async (label: string) => {
    const button = container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
    if (!button) throw new Error(`${label} was not rendered`);
    await act(async () => button.click());
  };
  const undo = async (message: string) => {
    await waitFor(() => vi.mocked(toast.success).mock.calls.some(([text]) => text === message));
    const [, options] = vi.mocked(toast.success).mock.calls.find(([text]) => text === message)!;
    const sent = fetchMock.mock.calls.length;
    await act(async () => (options?.action as unknown as { onClick: () => void }).onClick());
    await waitFor(() => fetchMock.mock.calls.length > sent);
    return fetchMock.mock.calls.slice(sent).map(([input, init]) => `${init?.method ?? 'GET'} ${String(input)}`);
  };

  await click('Unsubscribe from Fox Comic');
  expect((await undo('Unsubscribed from Fox Comic')).join()).toContain('pool');
  await click('Unfollow rukis');
  expect((await undo('Unfollowed rukis')).join()).toContain('artist');
});

it('says why a pool could not be unfollowed and offers no Undo', async () => {
  const answer = subscriptionsFetch();
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) =>
    String(input).includes('pool') && init?.method && init.method !== 'GET'
      ? Response.json({ error: 'Pool service down' }, { status: 500 })
      : answer(input, init)
  ));
  vi.mocked(toast.success).mockClear();
  vi.mocked(toast.error).mockClear();
  const container = await render();
  await waitFor(() => container.textContent?.includes('Fox Comic') ?? false);
  const button = container.querySelector<HTMLButtonElement>('button[aria-label="Unsubscribe from Fox Comic"]')!;
  await act(async () => button.click());
  await waitFor(() => vi.mocked(toast.error).mock.calls.length > 0);

  expect(String(vi.mocked(toast.error).mock.calls[0][0])).toContain('Pool service down');
  expect(toast.success).not.toHaveBeenCalled();
});

it('takes a pasted list of searches when nothing is followed yet', async () => {
  const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) =>
    init?.method === 'PUT'
      ? new Response(init.body as string, { status: 200 })
      : Response.json({ tags: [], artists: [], artistErrors: [], targets: [], pools: [] })
  );
  vi.stubGlobal('fetch', fetchMock);
  const container = await render();
  await waitFor(() => container.textContent?.includes('Nothing followed yet') ?? false);
  const showText = Array.from(container.querySelectorAll('button')).find(
    (button) => button.textContent === 'Show as text'
  );
  if (!showText) throw new Error('Show as text was not rendered');
  expect(container.querySelector('[aria-label="Edit searches"]')).toBeNull();
  await act(async () => showText.click());
  const textarea = container.querySelector('textarea');
  if (!textarea) throw new Error('Tag textarea was not rendered');
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(textarea, 'wolf\nred_fox');
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  });
  const save = Array.from(container.querySelectorAll('button')).find(
    (button) => button.textContent === 'Save searches'
  );
  await act(async () => save?.click());
  await waitFor(() => fetchMock.mock.calls.some(([, init]) => init?.method === 'PUT'));
  const put = fetchMock.mock.calls.find(([, init]) => init?.method === 'PUT');
  expect(String(put?.[0])).toBe('/api/settings/subscriptions/tags');
  expect(JSON.parse(String(put?.[1]?.body))).toEqual(expect.objectContaining({ tags: ['wolf', 'red_fox'] }));
});
