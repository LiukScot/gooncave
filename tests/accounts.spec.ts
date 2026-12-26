import { expect, test, type Page } from './helpers';

const rule34 = {
  id: 'r34', name: 'Rule34', engine: 'gelbooru', baseUrl: 'https://api.rule34.xxx',
  enabled: true, username: '4141023', hasApiKey: false, hasSessionCookie: true, isPreset: true,
  presetKey: 'RULE34', engineCredentialSchema: 'userid+apikey', engineSupportsSessionCookie: true,
  browserSignIn: 'Rule34', sortOrder: 0, siteAutoSyncMidnight: false, siteReverseSyncEnabled: false,
  siteAutoFavEnabled: false, createdAt: '2026-01-01', updatedAt: '2026-01-01',
  access: {
    read: { state: 'unchecked', message: null },
    favorites: { state: 'missing', message: 'Add your API key.' },
    login: { state: 'unchecked', message: null }
  }
};

/**
 * Rule34 as the issue found it: signed in, but every search refused for a missing key. The core
 * keeps what a check found and lists it, as this stub does.
 */
const stubRule34 = async (page: Page) => {
  let site = rule34;
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [site] } }));
  await page.route('**/booru-sites/r34/test', (route) => {
    const access = {
      read: { state: 'missing', message: 'The site needs your User ID and API key to search. Add them to this site in Accounts.' },
      favorites: { state: 'missing', message: 'Add your API key.' },
      login: { state: 'ok', message: null }
    };
    site = { ...rule34, access };
    return route.fulfill({ json: access });
  });
};

const fitsTheWidth = (page: Page) =>
  page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth);

for (const [device, size] of [['phone', { width: 375, height: 812 }], ['desktop', { width: 1280, height: 800 }]] as const) {
  test(`on a ${device}, a site says what works and the fix sits beside what does not`, async ({ page }) => {
    await page.setViewportSize(size);
    await stubRule34(page);
    await page.goto('/app/settings/accounts');
    const row = page.getByRole('link', { name: /Rule34/ });
    // Rule34 has no answer yet, so the list asks it once and shows what it said.
    await expect(row).toContainText('The site needs your User ID and API key to search.');
    await expect(row.locator('.site-access-chip', { hasText: 'Favorites' })).toHaveText('Favorites: needs setup');
    await expect(row.locator('.site-access-chip', { hasText: 'Login' })).toHaveText('Login: works');
    expect(await fitsTheWidth(page)).toBe(true);

    await row.click();
    await expect(page).toHaveURL(/\/app\/settings\/accounts\/r34$/);
    // The sign-in works while the search fails: the two are checked apart.
    await expect(page.getByText('Signed in as 4141023.')).toBeVisible();
    await expect(page.getByText('The site needs your User ID and API key to search.', { exact: false })).toBeVisible();
    const keyPage = page.getByRole('link', { name: 'Open the key page' }).first();
    await expect(keyPage).toHaveAttribute('href', 'https://rule34.xxx/index.php?page=account&s=options');
    await expect(keyPage).toBeInViewport();
    const support = page.getByRole('table', { name: 'Supported features' });
    await expect(support.getByRole('row', { name: /Supported/ })).toContainText('Favorites');
    await expect(support.getByRole('row', { name: /Unavailable/ })).toContainText('Voting · Pools');
    expect(await fitsTheWidth(page)).toBe(true);

    await page.getByRole('link', { name: 'Back to Accounts' }).click();
    await expect(page).toHaveURL(/\/app\/settings\/accounts$/);
    // The list shows the check the site page made, as the core keeps it.
    await expect(row).toContainText('The site needs your User ID and API key to search.');
  });
}

test('the site page works from the keyboard', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  await stubRule34(page);
  await page.goto('/app/settings/accounts');
  await page.getByRole('link', { name: /Rule34/ }).focus();
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/\/app\/settings\/accounts\/r34$/);
  await page.getByRole('button', { name: 'Check again' }).last().focus();
  await expect(page.getByRole('button', { name: 'Check again' }).last()).toBeFocused();
});

test('on a phone, a suggested site is added from its own page and opens its page', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  await page.route('**/booru-sites/*/test', (route) => route.fulfill({ json: {
    read: { state: 'ok', message: null },
    favorites: { state: 'missing', message: 'Add your username and API key.' },
    login: null
  } }));
  await page.goto('/app/settings/accounts');
  await page.getByRole('link', { name: 'Add site' }).click();
  await expect(page).toHaveURL(/\/app\/settings\/accounts\/add$/);
  await page.getByRole('button', { name: /^e926/ }).click();
  await expect(page.getByText('Favorites need your Username and API key')).toBeVisible();
  expect(await fitsTheWidth(page)).toBe(true);
  await page.getByRole('button', { name: 'Add e926' }).click();
  await expect(page).toHaveURL(/\/app\/settings\/accounts\/[0-9a-f-]{36}$/);
  await expect(page.getByRole('heading', { name: 'e926' })).toBeVisible();
  // A new site starts with automatic sync and auto-favorite on.
  await expect(page.getByRole('switch', { name: 'Automatic sync' })).toBeChecked();
  await expect(page.getByRole('switch', { name: 'Auto-favorite source matches' })).toBeChecked();
  await page.getByRole('link', { name: 'Back to Accounts' }).click();
  await page.getByRole('link', { name: 'Add site' }).click();
  await expect(page.getByRole('button', { name: /^e926/ })).toHaveCount(0);
  await page.request.delete(`/booru-sites/${(await page.request.get('/booru-sites').then((r) => r.json())).sites.find((s: { name: string }) => s.name === 'e926').id}`);
});

test('two enabled accounts offer matching once, even after resizing and reloading', async ({ page }) => {
  const ready = { ...rule34, access: { ...rule34.access, read: { state: 'ok', message: null } } };
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [
    ready, { ...ready, id: 'other', name: 'Example', baseUrl: 'https://example.test', presetKey: null }
  ] } }));
  await page.route('**/duplicates/settings', (route) => route.fulfill({ json: { enabled: false, style: null, preferredProviders: [] } }));
  await page.goto('/app/settings/accounts');
  const tip = page.getByRole('region', { name: 'Matching images' });
  await expect(tip.getByRole('link')).toHaveAttribute('href', '/app/settings/duplicates');
  for (const width of [1280, 768, 375]) {
    await page.setViewportSize({ width, height: 780 });
    await expect(tip).toBeVisible();
    expect(await fitsTheWidth(page)).toBe(true);
  }
  await tip.getByRole('button', { name: 'Dismiss Matching images' }).click();
  await page.reload();
  await expect(page.getByRole('link', { name: /Example/ })).toBeVisible();
  await expect(tip).toHaveCount(0);
});

test('the Explore panel offers the blacklist below sorting and remembers dismissal', async ({ page }) => {
  await stubRule34(page);
  await page.route('**/explore/posts?*', (route) => route.fulfill({ json: { posts: [], siteErrors: [], sites: ['r34'] } }));
  await page.route('**/settings/blacklist', (route) => route.fulfill({ json: {
    tags: [], applyToExplore: true, applyToSubscriptions: true, applyToGallery: true
  } }));
  await page.setViewportSize({ width: 390, height: 800 });
  await page.goto('/app/explore');
  const search = page.getByRole('button', { name: /Search and filter Explore/ });
  await search.click();
  const tip = page.getByRole('region', { name: 'Hide unwanted tags' });
  await expect(tip.getByRole('link')).toHaveAttribute('href', '/app/settings/blacklist');
  await tip.getByRole('button', { name: 'Dismiss Hide unwanted tags' }).click();
  await page.reload();
  await expect(page.getByText('No posts match this search.')).toBeVisible();
  await search.click();
  await expect(page.getByText('Order by', { exact: true })).toBeVisible();
  await expect(tip).toHaveCount(0);
});
