import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import type { ExplorePost } from '../frontend/src/api';

import { expect, test } from './helpers';

test('opens the gallery without login and keeps a setting after reload', async ({ page }) => {
  await page.goto('/');
  await expect(page).toHaveURL(/\/app\/gallery$/);
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await page.goto('/app/settings/extra');
  const setting = page.getByRole('switch', { name: 'Library stars' });
  const initial = await setting.isChecked();
  const save = page.waitForResponse((response) => response.url().endsWith('/settings/extra') && response.request().method() === 'PUT');
  await setting.click();
  await expect(setting).toBeChecked({ checked: !initial });
  expect((await save).ok()).toBeTruthy();
  await page.reload();
  await expect(setting).toBeChecked({ checked: !initial });
});

test('Subscribed reads the feed of the sites on screen', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.request.put('/settings/subscriptions/tags', { data: { tags: ['fixture_artist'] } });
  let requestedSites: string | null = null;
  const posts: ExplorePost[] = ['7', '8'].map((id) => ({
    remoteId: id, siteId: 'fixture', siteName: 'Fixture', engine: 'moebooru',
    previewUrl: '/favicon.png', sampleUrl: '/favicon.png', fileUrl: '/favicon.png',
    width: 100, height: 100, score: null, rating: null, md5: null, createdAt: null,
    tags: [{ tag: 'fixture_artist', category: 'artist' }], favCount: null, uploader: null,
    fileExt: 'png', fileSize: null, favorited: false, voted: null,
    sourceUrl: `https://fixture.invalid/post/show/${id}`, parentId: null, hasChildren: false, poolIds: []
  }));
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'moebooru', baseUrl: 'https://fixture.invalid',
    enabled: true, username: null, hasApiKey: false, hasSessionCookie: false,
    engineCredentialSchema: 'none', sortOrder: 0
  }] } }));
  await page.route('**/explore/posts?*', (route) => route.fulfill({ json: { posts: [], siteErrors: [], sites: ['fixture'] } }));
  await page.route('**/explore/subscriptions?*', (route) => {
    requestedSites = new URL(route.request().url()).searchParams.get('sites');
    return route.fulfill({ json: { posts, hasMore: false, nextCursor: null, siteErrors: [
      { siteId: 'fixture', siteName: 'Fixture', error: 'The site is limiting requests. Wait a moment and try again.' }
    ] } });
  });
  await page.route(/\/explore\/post(?:-tags|-text|-relations|-pools)?\?/, (route) => route.fulfill({ json: {
    post: posts[1], tags: posts[1].tags, title: null, description: null, parent: null, children: [], pools: []
  } }));
  try {
    await page.goto('/app/explore');
    await page.getByRole('button', { name: 'Open menu' }).click();
    await page.getByRole('link', { name: 'Subscriptions', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Subscriptions', exact: true })).toBeVisible();
    await expect(page.locator('[data-test-id="explore-card"]')).toHaveCount(2);
    // Only the sites on screen are read.
    expect(requestedSites).toBe('fixture');
    // A site the live feed could not read is reported, not hidden.
    await expect(page.locator('[data-sonner-toast]')).toContainText('Fixture: The site is limiting requests.');
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
  } finally {
    await page.request.put('/settings/subscriptions/tags', { data: { tags: [] } });
  }
});

test('while the first Subscriptions page waits, the bar moves until the sync counts its searches', async ({ page }) => {
  await page.request.put('/settings/subscriptions/tags', { data: { tags: ['fixture_artist'] } });
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'moebooru', baseUrl: 'https://fixture.invalid',
    enabled: true, username: null, hasApiKey: false, hasSessionCookie: false,
    engineCredentialSchema: 'none', sortOrder: 0
  }] } }));
  // The feed stays open while the core prepares the searches, then counts them.
  await page.route('**/explore/subscriptions?*', () => undefined);
  const idle = { slowSites: [], slowConnection: false };
  let progress: { read: number | null; total: number | null; sites: string[] | null } = { read: null, total: null, sites: null };
  await page.route('**/explore/subscriptions/progress', (route) => route.fulfill({ json: { ...progress, ...idle } }));
  try {
    await page.goto('/app/explore?feed=subscribed');
    const bar = page.getByRole('progressbar', { name: 'Reading your searches' });
    await expect(bar).toBeVisible();
    await expect(bar).not.toHaveAttribute('aria-valuenow');
    progress = { read: 3, total: 10, sites: ['Fixture'] };
    await expect(bar).toHaveAttribute('aria-valuenow', '3');
    await expect(page.getByText('3 of 10')).toBeVisible();
    await expect(page.getByText('Loading Fixture posts…')).toBeVisible();
    // One search goes from none read to done: the site says it, a count of 0 of 1 would not.
    progress = { read: 0, total: 1, sites: ['Fixture'] };
    await expect(bar).not.toHaveAttribute('aria-valuenow');
    await expect(page.getByText('0 of 1')).toHaveCount(0);
  } finally {
    await page.request.put('/settings/subscriptions/tags', { data: { tags: [] } });
  }
});

test('core startup failure remains visible and can be retried', async ({ page, allowConsoleError }) => {
  allowConsoleError(/\/device: .*status of 500/);
  await page.route('**/device', (route) => route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: 'Storage is unavailable.' }) }));
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Library unavailable' })).toBeVisible();
  await page.unroute('**/device');
  await page.getByRole('button', { name: 'Open library again' }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
});

test('File sources keeps automatic search independent from preferred sites', async ({ page }) => {
  let settings = { automatic: false, targets: [] as string[] };
  await page.route('**/sources', route => route.fulfill({ json: {
    sources: [{ key: 'e621', label: 'e621' }, { key: 'danbooru', label: 'DanbooruLongCustomSiteName' }],
    settings, progress: { total: 12, matched: 9, pending: 2, failed: 1, queued: 0 }
  } }));
  await page.route('**/sources/settings', route => {
    settings = { ...settings, ...route.request().postDataJSON() };
    return route.fulfill({ json: { settings } });
  });
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto('/app/settings/file-sources');
  const automatic = page.getByRole('switch', { name: 'Find sources automatically' });
  await automatic.click();
  await expect.poll(() => settings.automatic).toBe(true);
  await page.getByRole('button', { name: /^Preferred sites/ }).click();
  await page.getByRole('button', { name: 'e621', exact: true }).click();
  await expect.poll(() => settings.targets).toEqual(['e621']);
  await expect(page.getByRole('button', { name: 'e621', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('button', { name: 'Any site', exact: true }).click();
  await expect.poll(() => settings.targets).toEqual([]);
  await expect(automatic).toBeChecked();
  for (const width of [375, 767, 768, 1200]) {
    await page.setViewportSize({ width, height: 812 });
    const label = page.getByText('DanbooruLongCustomSiteName', { exact: true });
    expect(await label.evaluate(el => el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight)).toBe(true);
    const heights = await page.locator('.preferred-sites button').evaluateAll(buttons => buttons.map(b => b.getBoundingClientRect().height));
    expect(new Set(heights).size).toBe(1);
    await expect(page.getByText(/Visible sites|Files by site|Source details/)).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  }
  await page.reload();
  await expect(automatic).toBeChecked();
  await expect(page.getByRole('button', { name: /^Preferred sites/ })).toContainText('Any site');
});

test('File sources saves a device-only key without exposing it after reload', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/app/settings/file-sources');
  await expect(page.getByRole('link', { name: 'Configure accounts', exact: true })).toHaveAttribute('href', '/app/settings/accounts');
  await page.getByRole('button', { name: 'Add key', exact: true }).click();
  await page.getByLabel('API key', { exact: true }).fill('fixture-source-key');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(page.getByText('Key saved', { exact: true })).toBeVisible();
  await page.reload();
  await expect(page.getByText('Key saved', { exact: true })).toBeVisible();
  const credentials = await page.request.get('/credentials');
  expect(await credentials.text()).not.toContain('fixture-source-key');
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
  await page.getByRole('button', { name: 'Remove key', exact: true }).click();
  await expect(page.getByText('No key', { exact: true })).toBeVisible();
});

test('Explore offers account setup and subscriptions save searches after reload', async ({ page }) => {
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [] } }));
  await page.goto('/app/explore');
  await expect(page.getByRole('heading', { name: 'Explore', exact: true })).toBeVisible();
  await page.getByRole('link', { name: 'Connect an account', exact: true }).click();
  await expect(page).toHaveURL(/\/app\/settings\/accounts$/);
  await expect(page.getByText('Your sites and what works on each. Open a site to fix what does not.')).toBeVisible();
  await page.goto('/app/settings/subscriptions');
  const textEditor = page.getByRole('button', { name: 'Show as text', exact: true });
  const searches = page.getByRole('textbox', { name: 'One search per row' });
  await textEditor.click();
  await searches.fill('fixture_artist score:>10\nfixture_search');
  const saved = page.waitForResponse((response) => response.url().endsWith('/settings/subscriptions/tags') && response.request().method() === 'PUT');
  await page.getByRole('button', { name: 'Save searches' }).click();
  expect((await saved).ok()).toBeTruthy();
  await page.reload();
  await textEditor.click();
  await expect(searches).toHaveValue('fixture_artist score:>10\nfixture_search');
  await searches.fill('');
  await page.getByRole('button', { name: 'Save searches' }).click();
  await expect(page.getByRole('button', { name: 'Save searches' })).toBeDisabled();
});

test('mobile bank details lead to the copy button before Sponsors', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto(pathToFileURL(resolve('website/support.html')).href);
  await page.getByRole('button', { name: 'Show bank details' }).press('Enter');
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: 'Copy IBAN' })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('link', { name: 'Sponsor on GitHub' })).toBeFocused();
});
