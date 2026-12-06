import { expect, test } from './helpers';

// The scan reads files from disk, so on a device that frees them it skips the copies in the
// cloud; the page points to Keep every file and still lets the person choose for the whole library.
test('Matching images leads a device that frees files to Keep every file', async ({ page }) => {
  await page.route('**/originals', async (route) => {
    if (route.request().method() !== 'GET') return route.fallback();
    const response = await route.fetch();
    await route.fulfill({ response, json: { ...(await response.json()), keepAll: false } });
  });
  await page.goto('/app/settings/duplicates');

  await expect(page.getByRole('radio', { name: /Keep every favorite/ })).toBeEnabled();
  await page.getByRole('link', { name: /Keep every file/ }).click();

  await expect(page).toHaveURL(/\/app\/settings\/sync#originals-keep-all$/);
  await expect(page.getByRole('checkbox', { name: 'Keep every file on this device' })).toBeFocused();
});

test('Matching images has no Keep every file link on a device that keeps every file', async ({ page }) => {
  await page.goto('/app/settings/duplicates');

  await expect(page.getByRole('radio', { name: /Keep every favorite/ })).toBeEnabled();
  await expect(page.getByRole('link', { name: /Keep every file/ })).toHaveCount(0);
});
