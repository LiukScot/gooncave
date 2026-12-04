import { expect, test } from './helpers';
import { PHONE, openExplore, swipeNext } from './phoneFixtures';

test.use({ launchOptions: PHONE.launchOptions });

test.describe('phone detail actions', () => {
  test.use({ hasTouch: PHONE.hasTouch, isMobile: PHONE.isMobile, viewport: PHONE.viewport });

  test('Explore fullscreen shows only the exit button', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page);
    await page.getByRole('button', { name: 'View fullscreen', exact: true }).tap();
    const frame = page.locator('.file-detail-frame.is-fullscreen');
    await expect(frame.getByRole('button')).toHaveCount(1);
    await expect(frame.getByRole('button', { name: 'Exit fullscreen', exact: true })).toBeVisible();
  });

  test('with Actions in fullscreen, only the More actions button sits left of the exit button, in its size, and its menu opens on top', async ({ page }) => {
    // Only this page sees the setting on: the database is shared with tests running alongside.
    await page.route('**/settings/extra', async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...(await response.json()), fullscreenActions: true } });
    });
    await page.goto('/app/gallery');
    await openExplore(page);
    // Not tap(): it scrolls the frame sideways to reach the button, and the exit button with it.
    await page.getByRole('button', { name: 'View fullscreen', exact: true }).dispatchEvent('click');
    await expect(page.locator('.file-detail-frame.is-fullscreen')).toBeVisible();
    const exit = page.getByRole('button', { name: 'Exit fullscreen', exact: true });
    const trigger = page.locator('.phone-actions').getByRole('button', { name: 'More actions' });
    await expect(trigger).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    // The quick action of the corner goes into the menu: one button, nothing beside it.
    await expect(page.locator('.phone-actions').getByRole('button')).toHaveCount(1);
    const [exitBox, triggerBox] = [(await exit.boundingBox())!, (await trigger.boundingBox())!];
    expect(triggerBox.x + triggerBox.width).toBeLessThanOrEqual(exitBox.x);
    expect(triggerBox.y + triggerBox.height / 2).toBeCloseTo(exitBox.y + exitBox.height / 2, 0);
    expect(triggerBox.width).toBeCloseTo(exitBox.width, 0);
    // Hit-testing, not only geometry: the fullscreen layer must not cover the buttons.
    const onTop = (box: { x: number; y: number; width: number; height: number }, selector: string) =>
      page.evaluate(([x, y, s]) => !!document.elementFromPoint(x as number, y as number)?.closest(s as string),
        [box.x + box.width / 2, box.y + box.height / 2, selector]);
    expect(await onTop(triggerBox, '.file-detail-more-action')).toBe(true);
    await trigger.tap();
    const menu = page.getByRole('dialog', { name: 'Actions for this post' });
    await expect(menu).toBeVisible();
    await page.waitForFunction(() => document.querySelector('.more-actions-menu')?.getAnimations().length === 0);
    expect(await onTop((await menu.boundingBox())!, '.more-actions-menu')).toBe(true);
    // The favorite joins the menu as a row of its own: as wide as the others, never over them.
    await expect(menu.getByRole('button', { name: 'Favorite', exact: true })).toBeVisible();
    const rows = await menu.getByRole('button').evaluateAll((buttons) =>
      buttons.map((button) => button.getBoundingClientRect().toJSON() as DOMRect).sort((a, b) => a.y - b.y));
    expect(rows.length).toBeGreaterThan(2);
    for (const [above, below] of rows.slice(1).map((row, index) => [rows[index], row])) {
      expect(above.bottom).toBeLessThanOrEqual(below.top + 1);
      expect(Math.abs(above.width - below.width)).toBeLessThan(1);
    }
  });

  test('the favorite and vote buttons sit at the bottom right of the screen at every width', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page);
    const cluster = page.locator('.phone-actions');
    await expect(cluster).toBeVisible();
    const corner = () => cluster.evaluate((element) => {
      const box = element.getBoundingClientRect();
      return { right: window.innerWidth - box.right, bottom: window.innerHeight - box.bottom, inFrame: !!element.closest('.file-detail-frame') };
    });
    const before = await corner();
    expect(before).toEqual({ right: 20, bottom: 20, inFrame: false });
    const toastGap = await page.evaluate(() => {
      const probe = document.createElement('div');
      probe.style.cssText = 'position:fixed;bottom:var(--toast-offset-bottom);height:1px;width:1px';
      document.body.append(probe);
      const gap = window.innerHeight - probe.getBoundingClientRect().bottom;
      probe.remove();
      return gap;
    });
    expect(toastGap).toBeGreaterThan(await cluster.evaluate((element) => element.getBoundingClientRect().height + 16));
    await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
    expect(await corner()).toEqual(before);
    await page.setViewportSize({ width: 1200, height: 852 });
    await expect(cluster).toBeVisible();
    expect(await corner()).toEqual({ right: 24, bottom: 24, inFrame: false });
  });

  for (const width of [375, 749]) {
    test(`at ${width}px the actions open in a menu above the More actions button, one row per action`, async ({ page }) => {
      await page.setViewportSize({ width, height: 812 });
      await page.goto('/app/gallery');
      await openExplore(page);
      const trigger = page.locator('.phone-actions').getByRole('button', { name: 'More actions' });
      await trigger.click();
      const menu = page.getByRole('dialog', { name: 'Actions for this post' });
      await expect(menu).toBeVisible();
      await page.waitForFunction(() => document.querySelector('.more-actions-menu')?.getAnimations().length === 0);
      const [box, button] = [(await menu.boundingBox())!, (await trigger.boundingBox())!];
      expect(box.y + box.height).toBeLessThanOrEqual(button.y);
      expect(Math.abs(box.x + box.width - (button.x + button.width))).toBeLessThan(1);
      expect(box.x).toBeGreaterThanOrEqual(0);
    });
  }

  test('Explore keeps the favorite in the corner, and sharing and voting in the actions panel', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page);
    const corner = page.locator('.phone-actions');
    await expect(corner.getByRole('button', { name: 'Favorite', exact: true })).toBeVisible();
    await expect(corner.getByRole('button', { name: 'Vote up' })).toHaveCount(0);
    const scrolled = await page.evaluate(() => window.scrollY);
    await corner.getByRole('button', { name: 'More actions' }).click();
    const panel = page.getByRole('dialog', { name: 'Actions for this post' });
    // The votes are rows of the same plain list as Share: named, as wide as it, one under the other.
    await expect(panel.getByRole('heading', { name: 'Actions', exact: true })).toHaveCount(0);
    const vote = panel.getByRole('group', { name: 'Vote' });
    const rows = [vote.getByRole('button', { name: 'Vote up' }), vote.getByRole('button', { name: 'Vote down' }), panel.locator('.panel-pill')];
    await expect(rows[0]).toHaveText('Vote up');
    await expect(rows[1]).toHaveText('Vote down');
    await expect(rows[2]).toHaveText('Share');
    // Measured while the menu still opens, the rows are mid-scale and their widths differ.
    await page.waitForFunction(() => document.querySelector('.more-actions-menu')?.getAnimations().length === 0);
    const boxes = await Promise.all(rows.map(async (row) => (await row.boundingBox())!));
    for (const [above, below] of [[boxes[0], boxes[1]], [boxes[1], boxes[2]]]) {
      expect(above.y + above.height).toBeLessThanOrEqual(below.y + 1);
      expect(Math.abs(above.width - below.width)).toBeLessThan(1);
    }
    expect(await page.evaluate(() => window.scrollY)).toBe(scrolled);
    await page.keyboard.press('Escape');
    await expect(panel).toBeHidden();
    await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  });

  test('the quick button chosen in Appearance replaces the favorite beside the menu', async ({ page }) => {
    await page.goto('/app/settings/appearance');
    const picker = page.getByRole('radiogroup', { name: 'Open post in Explore' });
    await expect(picker.getByRole('radio', { name: 'Favorite' })).toBeChecked();
    await picker.getByText('Share', { exact: true }).click();
    await expect(picker.getByRole('radio', { name: 'Share' })).toBeChecked();

    await page.goto('/app/gallery');
    await openExplore(page);
    const corner = page.locator('.phone-actions');
    await expect(corner.getByRole('button', { name: 'Share' })).toBeVisible();
    await expect(corner.getByRole('button', { name: 'Favorite', exact: true })).toHaveCount(0);
    await corner.getByRole('button', { name: 'More actions' }).click();
    const panel = page.getByRole('dialog', { name: 'Actions for this post' });
    await expect(panel.getByRole('button', { name: 'Favorite', exact: true })).toBeVisible();
    await expect(panel.getByRole('button', { name: 'Share' })).toHaveCount(0);
    await page.keyboard.press('Escape');

    await page.goto('/app/settings/appearance');
    await page.getByRole('radiogroup', { name: 'Open post in Explore' }).getByText('None', { exact: true }).click();
    await page.getByRole('radiogroup', { name: 'Library', exact: true }).getByText('None', { exact: true }).click();
    await page.goto('/app/gallery');
    await expect(page.locator('.search-lens-action')).toHaveCount(0);
    await expect(page.locator('.search-lens')).toBeVisible();
  });

  test('Explore fades the overlay and keeps the actions after a swipe', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page);
    const frame = page.locator('.file-detail-frame');
    const button = page.locator('.file-detail-panel-current .file-detail-fullscreen-btn');
    await expect(button).toHaveCSS('opacity', '1');
    await page.clock.install();
    await page.clock.fastForward(4_250);
    await expect(frame).not.toHaveClass(/is-overlay-active/);
    await swipeNext(page);
    await page.clock.runFor(250);
    await expect(page.locator('.file-detail-panel-current img.file-detail-media')).toHaveAttribute('alt', 'Post 2 on Fixture');
    await expect(page.locator('.phone-actions')).toBeVisible();
  });

  test('a post whose site gives the wrong width and height still shows its thumbnail only under the picture', async ({ page }) => {
    await page.goto('/app/gallery');
    // The fixture says 640×480; the picture it serves is square.
    await openExplore(page);
    const wrap = page.locator('.file-detail-panel-current .file-detail-media-wrap');
    const picture = wrap.locator('img.file-detail-media');
    await expect.poll(() => picture.evaluate((element: HTMLImageElement) => element.naturalWidth)).toBeGreaterThan(0);
    const natural = await picture.evaluate((element: HTMLImageElement) => element.naturalWidth / element.naturalHeight);
    expect(natural).toBeCloseTo(1, 2);
    const poster = () => wrap.evaluate((element) => {
      const style = getComputedStyle(element, '::before');
      return parseFloat(style.width) / parseFloat(style.height);
    });
    await expect.poll(poster).toBeCloseTo(natural, 2);
  });

  test('a video of another shape than its site says shows no copy of its thumbnail beside it, in or out of fullscreen', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page, '240x320');
    const wrap = page.locator('.file-detail-panel-current .file-detail-media-wrap');
    const video = wrap.locator('video.file-detail-media');
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.readyState)).toBeGreaterThanOrEqual(2);
    // Whether the thumbnail under the video reaches past the frame the video draws.
    const uncovered = () => wrap.evaluate((element) => {
      const poster = getComputedStyle(element, '::before');
      if (poster.display === 'none' || poster.backgroundImage === 'none') return false;
      const media = element.querySelector('video')!;
      const box = media.getBoundingClientRect();
      const scale = Math.min(box.width / media.videoWidth, box.height / media.videoHeight);
      return parseFloat(poster.width) > media.videoWidth * scale + 1 || parseFloat(poster.height) > media.videoHeight * scale + 1;
    });
    await expect.poll(uncovered).toBe(false);
    await page.getByRole('button', { name: 'View fullscreen', exact: true }).tap();
    await expect(page.locator('.file-detail-frame.is-fullscreen')).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await expect.poll(uncovered).toBe(false);
  });

  test('a swipe that starts on a link in the description moves to the next post', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page, false, '[The artist page with everything else](https://fixture.invalid/artist)');
    const link = page.locator('.file-detail-panel-current').getByRole('link', { name: 'The artist page' });
    await link.scrollIntoViewIfNeeded();
    // While the opening transition runs the page takes no touch at all.
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    const box = await link.boundingBox();
    if (!box) throw new Error('No link to swipe');
    // The whole drag runs along the link, so the finger lands on it.
    expect(box.width).toBeGreaterThan(page.viewportSize()!.width * 0.5);
    await swipeNext(page, link);
    await expect(page.locator('.file-detail-panel-current img.file-detail-media')).toHaveAttribute('alt', 'Post 2 on Fixture');
  });

  for (const view of ['Gallery', 'Explore']) {
    test(`${view} vertical drags do not toggle media controls`, async ({ page }) => {
      await page.goto('/app/gallery');
      if (view === 'Explore') await openExplore(page);
      else await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
      const frame = page.locator('.file-detail-frame');
      const media = page.locator('.file-detail-panel-current .file-detail-media');
      // Wait for navigation's snapshot to stop intercepting touches before freezing time.
      await expect.poll(() => media.evaluate((element) => {
        const box = element.getBoundingClientRect();
        return element.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
      })).toBe(true);
      await page.clock.install();
      const input = await page.context().newCDPSession(page);
      const drag = async (direction: number, visible: boolean) => {
        await media.scrollIntoViewIfNeeded();
        const box = await media.boundingBox();
        if (!box) throw new Error('No media to scroll');
        const x = box.x + box.width / 2;
        const y = box.y + box.height / 2;
        await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
        expect(await frame.evaluate((element) => element.classList.contains('is-overlay-active'))).toBe(visible);
        await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x, y: y + direction * 60 }] });
        await input.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
        expect(await frame.evaluate((element) => element.classList.contains('is-overlay-active'))).toBe(visible);
      };
      try {
        // Down from the top of the page is the drag into fullscreen.
        await drag(-1, true);
        await drag(-1, true);
        await media.tap();
        await expect(frame).not.toHaveClass(/is-overlay-active/);
        await drag(-1, false);
        await media.tap();
        await expect(frame).toHaveClass(/is-overlay-active/);
      } finally {
        await input.detach();
      }
    });
  }
});
