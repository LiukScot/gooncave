import { expect, test, type Page } from './helpers';

const UPDATE = {
  current: '1.9.0',
  latest: 'v1.10.0',
  newer: true,
  notes: '**New**\n- Something new',
  installs: false,
  url: 'https://github.com/lu-scot/gooncave/releases'
};

// The test core is a development build, which never reports a newer version by itself.
const answer = (page: Page, update: Partial<typeof UPDATE> = {}) =>
  page.route('**/update', (route) => route.fulfill({ json: { ...UPDATE, ...update } }));

const card = (page: Page) => page.getByRole('region', { name: 'New version' });

test('a phone shows the notice over the list, and closing it leaves the way in Settings', async ({ page }) => {
  await answer(page);
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto('/app/gallery');
  await expect(card(page)).toContainText('1.10.0 is out');
  await card(page).getByRole('button', { name: "What's new" }).click();
  const notes = page.getByRole('dialog', { name: 'GoonCave 1.10.0 is out' });
  await expect(notes.getByRole('listitem')).toHaveText('Something new');
  await expect(notes.getByRole('link', { name: 'Open releases' })).toHaveAttribute('href', UPDATE.url);
  await notes.getByRole('button', { name: 'Not now' }).click();

  await card(page).getByRole('button', { name: 'Close the notice about 1.10.0' }).click();
  await expect(card(page)).toHaveCount(0);
  await page.goto('/app/settings');
  await expect(page.getByRole('button', { name: 'Open menu, a new version is out' })).toBeVisible();
  await page.getByRole('button', { name: /GoonCave 1\.10\.0 is out/ }).click();
  await expect(notes).toBeVisible();
});

test('a wide window shows the notice once, in the side menu', async ({ page }) => {
  await answer(page);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/app/gallery');
  const menu = page.getByRole('navigation', { name: 'Main menu' });
  await expect(menu.getByRole('region', { name: 'New version' })).toBeVisible();
  await expect(card(page)).toHaveCount(1);
  await expect(menu.getByRole('link', { name: /Settings.*new version is out/ })).toBeVisible();
});

test('the same version shows no notice', async ({ page }) => {
  await answer(page, { current: '1.10.0', newer: false });
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto('/app/settings');
  await expect(page.getByRole('button', { name: 'Open menu' })).toBeVisible();
  await expect(page.getByRole('button', { name: /is out/ })).toHaveCount(0);
});

test('Extra waits for the update, follows the sidebar across widths and stays closed after visiting', async ({ page }) => {
  await answer(page);
  await page.addInitScript(() => {
    localStorage.setItem('gooncave:setup:first-launch', String(Date.now() - 24 * 60 * 60 * 1000));
  });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/app/gallery');
  await expect(card(page)).toBeVisible();
  const extra = page.getByRole('link', { name: 'Open Extra', exact: true });
  await expect(extra).toBeHidden();
  await card(page).getByRole('button', { name: /Close the notice/ }).click();
  await expect(extra).toBeVisible();
  await page.setViewportSize({ width: 390, height: 800 });
  await expect(extra).toBeHidden();
  await page.getByRole('button', { name: /Open menu/ }).click();
  await expect(page.getByRole('dialog').getByRole('link', { name: 'Open Extra' })).toBeVisible();
  await page.getByRole('dialog').getByRole('link', { name: 'Open Extra' }).click();
  await expect(page).toHaveURL(/\/app\/settings\/extra$/);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/app/gallery');
  await expect(page.getByRole('link', { name: /Settings.*new version is out/ })).toBeVisible();
  await expect(extra).toBeHidden();
});
