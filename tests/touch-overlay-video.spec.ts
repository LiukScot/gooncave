import { expect, test, videoFixture } from './helpers';
import { PHONE, openExplore } from './phoneFixtures';

test.use({ launchOptions: PHONE.launchOptions });

test.describe('phone video controls', () => {
  test.use({ hasTouch: PHONE.hasTouch, isMobile: PHONE.isMobile, viewport: PHONE.viewport });

  test('a Library video plays in its own tile instead of opening the file', async ({ page }) => {
    // Its own video: other tests delete the fixture files, and the order of tests is not fixed.
    const foldersResponse = await page.request.get('/folders');
    const { folders } = await foldersResponse.json() as { folders: { id: string }[] };
    const upload = await page.request.post(`/folders/${folders[0].id}/uploads`, {
      multipart: { files: { name: 'tile-inline.mp4', mimeType: 'video/mp4', buffer: videoFixture() } }
    });
    expect(upload.ok()).toBe(true);
    const { uploaded } = await upload.json() as { uploaded: { fileId: string }[] };
    try {
      await page.goto('/app/gallery');
      const tile = page.locator('.gallery-thumb').filter({ has: page.locator('[data-test-id="file-card"][aria-label*="tile-inline.mp4"]') });
      await tile.getByRole('button', { name: /^Play video/ }).tap();
      await expect(tile.locator('[data-test-id="gallery-inline-video"]')).toBeVisible();
      await expect(page).not.toHaveURL(/fileId=/);
    } finally {
      const removed = await page.request.delete(`/files/${uploaded[0].fileId}`);
      expect(removed.ok()).toBe(true);
    }
  });

  test('the buttons over a video are 48px and the video bar still fits beside them', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page, true);
    // The picture grows out of its tile while the post opens, scaling the buttons on it.
    await expect(page.locator('.page-shell.is-rising')).toHaveCount(0);
    const size = (selector: string) => page.locator(selector).first().evaluate((element) => {
      const { width, height } = element.getBoundingClientRect();
      return { width, height };
    });
    await expect(page.locator('.phone-actions')).toBeVisible();
    expect(await size('.phone-actions button')).toEqual({ width: 48, height: 48 });
    // Every button or pair of the corner has a shadow; a shadow per pair member would fall on its neighbour.
    const shadows = await page.locator('.phone-actions > *').evaluateAll((elements) =>
      elements.map((element) => getComputedStyle(element).boxShadow));
    expect(shadows.length).toBeGreaterThan(1);
    expect(shadows.filter((shadow) => shadow === 'none')).toEqual([]);
    // The picture shows through the buttons on it.
    const fill = await page.locator('.file-detail-panel-current .file-detail-fullscreen-btn')
      .evaluate((element) => getComputedStyle(element).backgroundColor);
    expect(fill).toMatch(/0\.62\)$/);
    expect(await size('.file-detail-panel-current .file-detail-fullscreen-btn')).toEqual({ width: 44, height: 44 });
    expect((await size('.file-detail-panel-current .video-controls')).height).toBe(44);

    const fits = await page.locator('.file-detail-panel-current').evaluate((panel) => {
      const bar = panel.querySelector('.video-controls-bar')!;
      const track = bar.querySelector('input[type="range"]')!.getBoundingClientRect();
      const fullscreen = panel.querySelector('.file-detail-fullscreen-btn')!.getBoundingClientRect();
      return {
        noOverflow: bar.scrollWidth <= bar.clientWidth,
        trackWidth: track.width,
        clearOfFullscreen: bar.getBoundingClientRect().right <= fullscreen.left
      };
    });
    expect(fits.noOverflow).toBe(true);
    expect(fits.clearOfFullscreen).toBe(true);
    expect(fits.trackWidth).toBeGreaterThan(40);
  });

  test('playing video controls share the touch timer and work in fullscreen', async ({ page }) => {
    // The fake clock below would hold the fullscreen animation; this test is about the timer.
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.goto('/app/gallery');
    await openExplore(page, true);
    await page.getByRole('button', { name: 'Play', exact: true }).tap();
    const video = page.locator('.file-detail-panel-current video');
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.paused)).toBe(false);
    const controls = page.locator('.video-controls');
    const button = page.locator('.file-detail-panel-current .file-detail-fullscreen-btn');
    await expect(controls).toHaveCSS('opacity', '1');
    await page.clock.install();
    await page.clock.fastForward(4_250);
    await expect(controls).toHaveCSS('opacity', '0');
    await expect(button).toHaveCSS('opacity', '1');
    await video.tap();
    await page.clock.runFor(300);
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.paused)).toBe(false);
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(button).toHaveCSS('opacity', '1');
    await button.tap();
    const exit = page.locator('.file-detail-frame > .file-detail-fullscreen-btn');
    await expect(exit).toHaveCSS('opacity', '1');
    await video.tap({ position: { x: 40, y: 100 } });
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.paused)).toBe(false);
    await page.clock.fastForward(4_250);
    await expect(controls).toHaveCSS('opacity', '0');
    await expect(exit).toHaveCSS('opacity', '1');
    // Two quick taps are the double tap that leaves fullscreen.
    await page.waitForTimeout(500);
    await video.tap({ position: { x: 40, y: 100 } });
    await expect(exit).toHaveCSS('opacity', '1');
    await exit.tap();
    await expect(page.locator('.file-detail-frame')).not.toHaveClass(/is-fullscreen/);
  });

  test('the gallery video bar stays beside fullscreen when it fits', async ({ page }) => {
    const settingsResponse = await page.request.get('/settings/extra');
    const settings = await settingsResponse.json();
    await page.route('**/settings/extra', (route) => route.fulfill({ json: { ...settings, starsEnabled: false } }));
    const foldersResponse = await page.request.get('/folders');
    const { folders } = await foldersResponse.json() as { folders: { id: string }[] };
    const upload = await page.request.post(`/folders/${folders[0].id}/uploads`, {
      multipart: { files: { name: 'overlay-inline.mp4', mimeType: 'video/mp4', buffer: videoFixture() } }
    });
    expect(upload.ok()).toBe(true);
    const { uploaded } = await upload.json() as { uploaded: { fileId: string }[] };
    expect(uploaded).toHaveLength(1);
    try {
      await page.goto(`/app/gallery?fileId=${uploaded[0].fileId}`);
      const controls = page.locator('.video-controls');
      await expect(controls).toBeVisible();
      for (const width of [375, 480, 640]) {
        await page.setViewportSize({ width, height: 812 });
        const row = await controls.evaluate((element) => {
          const bar = element.getBoundingClientRect();
          const button = document.querySelector('.file-detail-panel-current .file-detail-fullscreen-btn')!.getBoundingClientRect();
          const seek = document.querySelector('.video-controls-seek')!.getBoundingClientRect();
          return { gap: button.left - bar.right, verticalOffset: Math.abs(button.top - bar.top), seek: seek.width };
        });
        expect(row.verticalOffset).toBeLessThan(1);
        expect(row.gap).toBeGreaterThanOrEqual(8);
        expect(row.seek).toBeGreaterThan(0);
      }
    } finally {
      const removed = await page.request.delete(`/files/${uploaded[0].fileId}`);
      expect(removed.ok()).toBe(true);
    }
  });

  test('a double click on the left of a gallery video skips back, two real taps on the right skip forward', async ({ page }) => {
    const foldersResponse = await page.request.get('/folders');
    const { folders } = await foldersResponse.json() as { folders: { id: string }[] };
    const upload = await page.request.post(`/folders/${folders[0].id}/uploads`, {
      multipart: { files: { name: 'overlay-skip.mp4', mimeType: 'video/mp4', buffer: videoFixture() } }
    });
    expect(upload.ok()).toBe(true);
    const { uploaded } = await upload.json() as { uploaded: { fileId: string }[] };
    try {
      await page.goto(`/app/gallery?fileId=${uploaded[0].fileId}`);
      const video = page.locator('.file-detail-panel-current video');
      await expect(video).toBeVisible();
      await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
      const box = await video.boundingBox();
      if (!box) throw new Error('No video to tap');
      const y = box.y + box.height / 2;
      await page.mouse.dblclick(box.x + box.width * 0.15, y);
      await expect(page.locator('.video-skip-hint')).toHaveText('−10 s');
      await expect(page.locator('.file-detail-frame')).not.toHaveClass(/is-fullscreen/);

      // iOS does not reliably turn two quick taps into a dblclick.
      await page.evaluate(() => window.addEventListener('dblclick', (event) => event.stopPropagation(), true));
      const frame = page.locator('.file-detail-frame');
      await page.clock.install();
      await page.clock.fastForward(4_250);
      await expect(frame).not.toHaveClass(/is-overlay-active/);
      const x = box.x + box.width * 0.85;
      // Records whether the controls came up at any moment, not only at the end.
      await frame.evaluate((element) => {
        const seen = { shown: false };
        (window as unknown as { overlaySeen: typeof seen }).overlaySeen = seen;
        new MutationObserver(() => {
          if (element.classList.contains('is-overlay-active')) seen.shown = true;
        }).observe(element, { attributes: true, attributeFilter: ['class'] });
      });
      await page.touchscreen.tap(x, y);
      await page.touchscreen.tap(x, y);
      await expect(page.locator('.video-skip-hint')).toHaveText('+10 s');
      await expect(frame).not.toHaveClass(/is-fullscreen/);
      // The two taps skip; they do not also show the controls and the actions.
      await page.clock.runFor(400);
      expect(await page.evaluate(() => (window as unknown as { overlaySeen: { shown: boolean } }).overlaySeen.shown)).toBe(false);

    } finally {
      const removed = await page.request.delete(`/files/${uploaded[0].fileId}`);
      expect(removed.ok()).toBe(true);
    }
  });

  test('a fullscreen gallery video shows only the exit button beside its playback bar', async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 393, height: 852 });
    const settings = await (await page.request.get('/settings/extra')).json();
    await page.route('**/settings/extra', (route) => route.fulfill({ json: { ...settings, starsEnabled: true } }));
    const { folders } = await (await page.request.get('/folders')).json() as { folders: { id: string }[] };
    const upload = await page.request.post(`/folders/${folders[0].id}/uploads`, {
      multipart: { files: { name: 'fullscreen-layout.mp4', mimeType: 'video/mp4', buffer: videoFixture() } }
    });
    expect(upload.ok()).toBe(true);
    const { uploaded } = await upload.json() as { uploaded: { fileId: string }[] };
    expect(uploaded).toHaveLength(1);
    try {
      // A star count shows the star button, which fullscreen used to carry.
      await page.route(/\/files\?/, async (route) => {
        const response = await route.fetch();
        const body = await response.json() as { files: { stars: number }[] };
        for (const file of body.files) file.stars = 1;
        await route.fulfill({ response, json: body });
      });
      await page.goto(`/app/gallery?fileId=${uploaded[0].fileId}`);
      await expect.poll(() => page.locator('video').evaluate((element: HTMLVideoElement) => element.duration)).toBeGreaterThan(0);
      await page.getByRole('button', { name: 'View fullscreen', exact: true }).tap();
      const frame = page.locator('.file-detail-frame');
      await expect(frame.getByRole('button', { name: /^(Vote|Delete|Previous|Next|Back)/ })).toHaveCount(0);
      for (const viewport of [{ width: 320, height: 812 }, { width: 393, height: 852 }, { width: 852, height: 393 }]) {
        await page.setViewportSize(viewport);
        const layout = await frame.evaluate((element) => {
          const bar = element.querySelector('.video-controls')!.getBoundingClientRect();
          const exit = element.querySelector(':scope > .file-detail-fullscreen-btn')!.getBoundingClientRect();
          const seek = element.querySelector('.video-controls-seek')!.getBoundingClientRect();
          return { verticalOffset: Math.abs(bar.top - exit.top), gap: exit.left - bar.right, seekWidth: seek.width };
        });
        expect(layout.verticalOffset).toBeLessThan(1);
        expect(layout.gap).toBeGreaterThanOrEqual(8);
        expect(layout.seekWidth).toBeGreaterThan(0);
        if (viewport.width === 393) await page.screenshot({ path: testInfo.outputPath('fullscreen-controls.png') });
      }
      await page.getByRole('button', { name: 'Exit fullscreen', exact: true }).tap();
      await page.setViewportSize({ width: 393, height: 852 });
      await expect(page.locator('.phone-actions')).toBeVisible();
      await page.setViewportSize({ width: 1200, height: 852 });
      await expect(page.locator('.phone-actions')).toBeVisible();
    } finally {
      expect((await page.request.delete(`/files/${uploaded[0].fileId}`)).ok()).toBe(true);
    }
  });

  test('Explore wraps votes and favorite only when the controls need another row', async ({ page }, testInfo) => {
    await page.goto('/app/gallery');
    await openExplore(page, true);
    const seek = page.getByRole('slider', { name: 'Seek', exact: true });
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    for (const width of [320, 375, 480, 640, 1200]) {
      await page.setViewportSize({ width, height: 812 });
      await expect(page.locator('.phone-actions')).toHaveCount(1);
      await expect.poll(() => seek.evaluate((element) => element.getBoundingClientRect().width)).toBeGreaterThan(0);
      const layout = await seek.evaluate((element) => {
        const bar = element.closest('.video-controls')!.getBoundingClientRect();
        const actions = document.querySelector('.phone-actions')!.getBoundingClientRect();
        const fullscreen = document.querySelector('.file-detail-panel-current .file-detail-fullscreen-btn')!.getBoundingClientRect();
        return { actionsGap: bar.top - actions.bottom, verticalOffset: Math.abs(bar.top - fullscreen.top) };
      });
      {
        const touching = await seek.evaluate((element) => {
          const box = element.getBoundingClientRect();
          return Array.from(document.querySelectorAll('.phone-actions button')).some((button) => {
            const other = button.getBoundingClientRect();
            return box.left < other.right && box.right > other.left && box.top < other.bottom && box.bottom > other.top;
          });
        });
        expect(touching).toBe(false);
      }
      expect(layout.verticalOffset).toBeLessThan(1);
      const time = await page.locator('.video-controls-time').evaluate((element) => {
        const range = document.createRange();
        range.selectNodeContents(element);
        const rects = Array.from(range.getClientRects());
        const seek = document.querySelector('.video-controls-seek')!.getBoundingClientRect();
        return { lines: new Set(rects.map((rect) => rect.top)).size, right: element.getBoundingClientRect().right, seekLeft: seek.left };
      });
      expect(time.lines).toBe(1);
      expect(time.right).toBeLessThanOrEqual(time.seekLeft);
      if (width === 375 || width === 1200) await page.screenshot({ path: testInfo.outputPath(`explore-video-controls-${width}.png`) });
    }
    const overlaps = await seek.evaluate((element) => {
      const box = element.getBoundingClientRect();
      return Array.from(document.querySelectorAll('.phone-actions button, .file-detail-panel-current .file-detail-fullscreen-btn')).some((button) => {
        const other = button.getBoundingClientRect();
        return box.left < other.right && box.right > other.left && box.top < other.bottom && box.bottom > other.top;
      });
    });
    expect(overlaps).toBe(false);
  });

  test('Explore: the post that slides in carries the same buttons as the open post', async ({ page }) => {
    await page.goto('/app/gallery');
    await openExplore(page);
    const count = (panel: string, selector: string) => page.locator(`.file-detail-panel-${panel} ${selector}`).count();
    for (const selector of ['.file-detail-overlay-back', '.file-detail-fullscreen-btn']) {
      const open = await count('current', selector);
      expect(open, selector).toBeGreaterThan(0);
      expect(await count('next', selector), selector).toBe(open);
    }
    await expect(page.locator('.file-detail-panel-next .file-detail-tags')).toContainText('fixture_artist');
  });
});

test.describe('iPhone shared video controls', () => {
  test.use({
    hasTouch: true, isMobile: true, viewport: PHONE.viewport,
    userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148'
  });

  test('playing video and app actions toggle and auto-hide together after four seconds', async ({ page }) => {
    // The fake clock below would hold the fullscreen animation; this test is about the timer.
    await page.emulateMedia({ reducedMotion: 'reduce' });
    // Only this page sees the setting off: the database is shared with tests running alongside.
    await page.route('**/settings/extra', async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...(await response.json()), fullscreenActions: false } });
    });
    await page.goto('/app/gallery');
    await openExplore(page, true);
    const video = page.locator('.file-detail-panel-current video');
    await expect(video).not.toHaveAttribute('controls');
    await expect(page.locator('.file-detail-panel-current .file-detail-overlay-back')).toHaveCSS('top', '12px');
    await expect(video).toHaveAttribute('playsinline', '');
    // Play and pause sit in the middle; the rest of the picture takes the taps.
    await expect.poll(() => video.evaluate((element) => {
      const box = element.getBoundingClientRect();
      return element.contains(document.elementFromPoint(box.x + 40, box.y + 100));
    })).toBe(true);
    await page.clock.install();
    const controls = page.locator('.video-controls');
    // Out of fullscreen the phone buttons stay shown; with Actions in fullscreen off, fullscreen has none.
    const row = page.locator('.phone-actions');
    const fullscreen = page.locator('.file-detail-panel-current .file-detail-fullscreen-btn, .file-detail-frame > .file-detail-fullscreen-btn');
    const synced = async (opacity: string) => {
      await expect(controls).toHaveCSS('opacity', opacity);
      if (await row.count()) await expect(row).toHaveCSS('opacity', '1');
      await expect(fullscreen).toHaveCSS('opacity', '1');
      await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.paused)).toBe(false);
    };
    // Pressing Play hides the controls at once: the video is what the person wants to see.
    await page.getByRole('button', { name: 'Play', exact: true }).tap();
    await expect(page.locator('.file-detail-frame')).not.toHaveClass(/is-overlay-active/);
    await synced('0');
    for (const opacity of ['1', '0', '1']) {
      // Separate taps from the intentional double-tap fullscreen gesture.
      await page.waitForTimeout(500);
      await video.tap({ position: { x: 40, y: 100 } });
      await page.clock.runFor(300);
      await synced(opacity);
    }
    await page.getByRole('button', { name: 'Mute', exact: true }).tap();
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.muted)).toBe(true);
    await synced('1');
    await page.getByRole('slider', { name: 'Seek', exact: true }).fill('2');
    await expect.poll(() => video.evaluate((element: HTMLVideoElement) => element.currentTime)).toBeGreaterThanOrEqual(2);
    await fullscreen.tap();
    await synced('1');
    await page.clock.fastForward(3_500);
    await synced('1');
    await page.clock.fastForward(750);
    await synced('0');
    await video.tap();
    await page.clock.runFor(300);
    await synced('1');
    await page.getByRole('button', { name: 'Pause', exact: true }).tap();
    await page.clock.fastForward(4_250);
    await expect(controls).toHaveCSS('opacity', '1');
    await expect(row).toHaveCount(0);
    await page.getByRole('button', { name: 'Play', exact: true }).tap();
    await expect(page.locator('.file-detail-frame')).not.toHaveClass(/is-overlay-active/);
    await synced('0');
  });
});
