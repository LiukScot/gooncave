import { readFileSync } from 'node:fs';
import path from 'node:path';

import { expect, test, type Page } from './helpers';

const surfaces = (page: Page) =>
  page.evaluate(() => {
    const root = getComputedStyle(document.documentElement);
    return ['--page-background', '--background', '--card', '--muted', '--section'].map((token) =>
      root.getPropertyValue(token).trim()
    );
  });

const choose = async (page: Page, accent: string, mode = 'dark') => {
  await page.goto('/app/gallery');
  await page.evaluate(
    ([a, m]) => localStorage.setItem('gooncave:appearance', JSON.stringify({ mode: m, accent: a })),
    [accent, mode]
  );
  await page.reload();
};

test('the chosen colour changes the accent and never a surface', async ({ page }) => {
  await choose(page, 'blue');
  const base = await surfaces(page);
  const blue = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--primary'));
  await page.evaluate(() => localStorage.setItem('gooncave:appearance', JSON.stringify({ mode: 'dark', accent: 'tint-6' })));
  await page.reload();
  expect(await surfaces(page)).toEqual(base);
  expect(await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--primary'))).not.toBe(blue);
  expect(base[0]).toBe('0 0% 0%');
});

test('light mode keeps neutral greys for every colour', async ({ page }) => {
  await choose(page, 'tint-2', 'light');
  const first = await surfaces(page);
  await page.evaluate(() => localStorage.setItem('gooncave:appearance', JSON.stringify({ mode: 'light', accent: 'tint-9' })));
  await page.reload();
  expect(await surfaces(page)).toEqual(first);
});

test('only the open tab takes the chosen colour', async ({ page }) => {
  await choose(page, 'tint-6');
  const { fill, ink } = await page.evaluate(() => {
    const probe = document.createElement('div');
    probe.style.background = 'hsl(var(--primary))';
    probe.style.color = 'hsl(var(--primary-foreground))';
    document.body.append(probe);
    const { backgroundColor, color } = getComputedStyle(probe);
    probe.remove();
    return { fill: backgroundColor, ink: color };
  });
  const open = page.locator('.app-menu-link.is-active');
  await expect(open).toHaveCSS('background-color', fill);
  await expect(open).toHaveCSS('color', ink);
  await expect(page.locator('.app-menu-link:not(.is-active)').first()).not.toHaveCSS('background-color', fill);
});

test('a tonal button changes under the pointer', async ({ page }) => {
  await choose(page, 'blue');
  await page.getByRole('button', { name: /^Search and filter/ }).click();
  const button = page.getByRole('button', { name: 'Downloaded', exact: true });
  const atRest = await button.evaluate((element) => getComputedStyle(element).backgroundColor);
  await button.hover();
  await expect(button).not.toHaveCSS('background-color', atRest);
});

test('a chosen picture button keeps the colour under the pointer', async ({ page }) => {
  await choose(page, 'tint-6');
  await page.getByRole('button', { name: /landscape\.png/ }).click();
  await page.locator('.file-detail-panel-current .file-detail-media').hover();
  const button = page.locator('.file-detail-panel-current .file-detail-overlay-btn').first();
  await button.evaluate((element) => element.classList.add('is-on'));
  await button.hover();
  const fill = await page.evaluate(() => {
    const probe = document.createElement('div');
    probe.style.background = 'hsl(var(--primary))';
    document.body.append(probe);
    const { backgroundColor } = getComputedStyle(probe);
    probe.remove();
    return backgroundColor;
  });
  await expect(button).toHaveCSS('background-color', fill);
});

for (const mode of ['dark', 'light']) {
  test(`${mode}: an off switch stands out from its track`, async ({ page }) => {
    await choose(page, 'blue', mode);
    const ratio = await page.evaluate(() => {
      const luminance = (token: string) => {
        const probe = document.createElement('div');
        probe.style.color = `hsl(var(${token}))`;
        document.body.append(probe);
        const [r, g, b] = getComputedStyle(probe).color.match(/[\d.]+/g)!.map((value) => {
          const channel = Number(value) / 255;
          return channel <= 0.03928 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
        });
        probe.remove();
        return 0.2126 * r + 0.7152 * g + 0.0722 * b;
      };
      const [high, low] = [luminance('--input'), luminance('--muted')].sort((a, b) => b - a);
      return (high + 0.05) / (low + 0.05);
    });
    expect(ratio).toBeGreaterThanOrEqual(3);
  });
}

test('opening a picture does not repaint the page', async ({ page }) => {
  await choose(page, 'tint-4');
  // The appearance only: `--toast-floor` follows the controls at the bottom, which the detail adds.
  const appearance = () =>
    page.evaluate(() =>
      (document.documentElement.getAttribute('style') ?? '').replace(/--toast-floor:[^;]*;?\s*/, '').trim()
    );
  const before = await appearance();
  // The first card is a video, whose middle is its play button.
  await page.getByRole('button', { name: /landscape\.png/ }).click();
  await expect(page.locator('.file-detail-panel-current .file-detail-tags')).toBeVisible();
  await page.waitForTimeout(800);
  expect(await appearance()).toBe(before);
});

test('a style saved by an older version still opens the app', async ({ page }) => {
  await page.goto('/app/gallery');
  await page.evaluate(() =>
    localStorage.setItem('gooncave:appearance', JSON.stringify({ mode: 'dark', style: 'apple', accent: 'blue' }))
  );
  await page.goto('/app/settings/appearance');
  await expect(page.getByRole('heading', { name: 'Mode' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Style' })).toHaveCount(0);
});

test('the colours go round both ways, and a colour from any copy can be chosen', async ({ page }) => {
  await page.goto('/app/settings/appearance');
  const row = page.getByRole('radiogroup', { name: 'Accent colour' });
  await expect(row.getByRole('radio')).toHaveCount(13);
  for (const step of [-500, -500, -500, 500, 500, 500, 500, 500, 500]) {
    await row.evaluate((element, left) => element.scrollBy({ left }), step);
    await expect.poll(() => row.evaluate((element) =>
      element.scrollLeft > 0 && element.scrollWidth - element.clientWidth - element.scrollLeft > 0
    )).toBe(true);
  }
  await row.evaluate((element) => element.scrollBy({ left: -100 }));
  await page.locator('.appearance-accent-copy[aria-hidden] [title^="Pastel red"]').first().dispatchEvent('click');
  await expect(row.getByRole('radio', { name: /^Pastel red/ })).toBeChecked();
  await page.reload();
  const chosen = (await row.locator('.appearance-accent:has(input:checked)').nth(1).boundingBox())!;
  const shown = (await row.boundingBox())!;
  expect(chosen.x).toBeGreaterThanOrEqual(shown.x);
  expect(chosen.x + chosen.width).toBeLessThanOrEqual(shown.x + shown.width);
});

test('a Settings page on a phone ends where its content ends', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  await page.goto('/app/settings');
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();
  // Settings has no search button to clear, so nothing below the last section but the page margin.
  const below = await page.evaluate(() => {
    const shell = document.querySelector('.page-shell')!;
    const content = shell.lastElementChild!.getBoundingClientRect().bottom + window.scrollY;
    return document.documentElement.scrollHeight - content;
  });
  expect(below).toBeLessThanOrEqual(24);
});

test.describe('welcome', () => {
  test.use({ firstLaunch: true });

  test('Welcome uses the same artwork as the installed app', async ({ page }) => {
    await page.goto('/app/gallery');
    const icon = page.locator('.welcome header img');
    await expect(icon).toBeVisible();
    const response = await page.request.get(await icon.evaluate((image: HTMLImageElement) => image.currentSrc));
    expect((await response.body()).equals(readFileSync(path.resolve('desktop/icons/app-icon-512.png')))).toBe(true);
  });

  test('the desktop panels fit one palette and keep equal outer margins', async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto('/app/gallery');
    const panel = page.locator('.welcome-colours');
    await expect(panel).toBeVisible();
    const margins = await panel.evaluate(element => {
      const box = element.getBoundingClientRect();
      const row = element.querySelector('.appearance-accents')!.getBoundingClientRect();
      const visible = [...element.querySelectorAll('.appearance-accent-swatch')].filter(swatch => {
        const rect = swatch.getBoundingClientRect();
        return rect.left >= row.left - 1 && rect.right <= row.right + 1;
      });
      return [row.left - box.left, box.right - row.right, visible.length];
    });
    expect(margins[2]).toBe(13);
    expect(margins[0]).toBeCloseTo(margins[1], 0);
  });

  test.describe('touch help', () => {
    test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

    test('reading the statistics explanation leaves the choice open', async ({ page }) => {
      await page.goto('/app/gallery');
      await page.getByRole('button', { name: /With your permission/ }).tap();
      await expect(page.getByRole('dialog')).toContainText('Cloudflare');
      await page.keyboard.press('Escape');
      await page.getByRole('button', { name: 'Explore GoonCave' }).tap();
      await expect(page.getByRole('alert')).toBeVisible();
      await expect(page.getByRole('button', { name: 'Allow statistics' })).toBeFocused();
    });
  });

  test('an existing installation keeps its colours and must choose before either exit', async ({ page }) => {
    await choose(page, 'blue', 'light');
    const help = page.getByRole('button', { name: /With your permission/ });
    await help.hover();
    await expect(help).toHaveAttribute('title', /Cloudflare/);
    await help.focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('dialog')).toContainText('Cloudflare');
    await page.keyboard.press('Escape');
    await expect(page.getByRole('button', { name: 'Light' })).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByRole('radio', { name: 'Blue', exact: true })).toBeChecked();
    for (const width of [1200, 833, 832, 375]) {
      await page.setViewportSize({ width, height: 812 });
      expect(await page.evaluate(() => document.body.scrollWidth)).toBe(width);
    }
    for (const name of ['Explore GoonCave', 'Connect an account']) {
      await page.getByRole('button', { name }).click();
      await expect(page.getByRole('alert')).toBeVisible();
    }
    await page.getByRole('button', { name: 'Allow statistics' }).click();
    await page.getByRole('button', { name: 'No thanks' }).click();
    await page.getByRole('button', { name: 'Connect an account' }).click();
    await expect(page).toHaveURL(/settings\/accounts/);
    await page.goto('/app/settings/extra');
    const statistics = page.getByRole('switch', { name: 'Usage statistics' });
    await expect(statistics).toBeVisible();
    await expect(statistics).not.toBeChecked();
    for (const width of [375, 1200]) {
      await page.setViewportSize({ width, height: 812 });
      const history = page.getByRole('switch', { name: 'History', exact: true });
      expect((await statistics.boundingBox())!.x).toBeCloseTo((await history.boundingBox())!.x, 0);
    }
    await statistics.click();
    await expect(statistics).toBeChecked();
    await page.reload();
    await expect(statistics).toBeChecked();
    await statistics.click();
    await expect(statistics).not.toBeChecked();
    await page.reload();
    await expect(statistics).not.toBeChecked();
  });
});
