import { expect, test } from './helpers';
import { PHONE } from './phoneFixtures';

test.use({ launchOptions: PHONE.launchOptions });

test.describe('phone media controls', () => {
  test.use({ hasTouch: PHONE.hasTouch, isMobile: PHONE.isMobile, viewport: PHONE.viewport });

  test('the fullscreen button stays shown and tappable after the other controls fade', async ({ page }) => {
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    const button = page.locator('.file-detail-panel-current .file-detail-fullscreen-btn');
    await expect(button).toHaveCSS('opacity', '1');
    await page.clock.install();
    await page.clock.fastForward(4_250);
    await expect(button).toHaveCSS('opacity', '1');
    await expect(button).toHaveCSS('pointer-events', 'auto');
    await button.tap({ trial: true });
  });

  test('dragging the picture down from the top opens fullscreen, and a drag up or down leaves it', async ({ page }) => {
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    const frame = page.locator('.file-detail-frame');
    const wrap = page.locator('.file-detail-panel-current .file-detail-media-wrap');
    await expect(wrap.locator('img')).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    const input = await page.context().newCDPSession(page);
    const drag = async (distance: number) => {
      const box = await wrap.boundingBox();
      if (!box) throw new Error('No picture to drag');
      const x = box.x + box.width / 2;
      const y = box.y + box.height / 2;
      await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
      for (let step = 1; step <= 10; step += 1) {
        await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x, y: y + (distance * step) / 10 }] });
      }
      // The picture follows the finger before the release decides.
      const moved = await wrap.evaluate((element) => new DOMMatrix(getComputedStyle(element).transform).m42);
      await input.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      return moved;
    };
    // The page takes touches again once the fullscreen animation has run.
    const settled = () => expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    try {
      // What follows the picture on the page, like the related posts, stays under it during the drag.
      await wrap.evaluate((element) => {
        const below = document.createElement('div');
        below.className = 'drag-test-below';
        below.style.cssText = 'position:relative;height:400px;background:red';
        element.parentElement!.querySelector('.file-detail-body')!.prepend(below);
      });
      const box = (await wrap.boundingBox())!;
      const x = box.x + box.width / 2;
      const y = box.y + box.height / 2;
      await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
      for (let step = 1; step <= 10; step += 1) {
        await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x, y: y + 20 * step }] });
      }
      await expect
        .poll(() => wrap.evaluate((element) => new DOMMatrix(getComputedStyle(element).transform).m42))
        .toBeGreaterThan(60);
      const covered = await page.evaluate(
        ([px, py]) => document.elementFromPoint(px, py)?.closest('.drag-test-below') !== null,
        [x, box.y + box.height + 40]
      );
      await input.send('Input.dispatchTouchEvent', { type: 'touchCancel', touchPoints: [] });
      await page.evaluate(() => document.querySelector('.drag-test-below')?.remove());
      expect(covered).toBe(false);
      await settled();
      expect(await drag(200)).toBeGreaterThan(50);
      await expect(frame).toHaveClass(/is-fullscreen/);
      await settled();
      // Left another way, the picture is back in its place, not where the drag let go.
      await page.keyboard.press('Escape');
      await expect(frame).not.toHaveClass(/is-fullscreen/);
      await settled();
      await expect(wrap).toHaveCSS('transform', 'none');
      await drag(200);
      await expect(frame).toHaveClass(/is-fullscreen/);
      await settled();
      expect(await drag(-200)).toBeLessThan(-50);
      await expect(frame).not.toHaveClass(/is-fullscreen/);
      await settled();
      await drag(200);
      await expect(frame).toHaveClass(/is-fullscreen/);
      await settled();
      await drag(200);
      await expect(frame).not.toHaveClass(/is-fullscreen/);
      await settled();
      // Further down the page, the same drag scrolls instead.
      // A file with few tags fits the screen. The body's height is the screen's, so padding would
      // not lengthen the page: a block after it does, whatever the data.
      await page.evaluate(() => {
        const room = document.createElement('div');
        room.style.height = '100vh';
        document.body.append(room);
        window.scrollTo(0, 40);
      });
      await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(0);
      await drag(200);
      await expect(frame).not.toHaveClass(/is-fullscreen/);
    } finally {
      await input.detach();
    }
  });

  test('a double tap on the picture enters fullscreen, and with Double tap in fullscreen set to Leave another leaves it', async ({ page }) => {
    // Only this page sees the setting: the database is shared with tests running alongside.
    await page.route('**/settings/extra', async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...(await response.json()), doubleTap: 'exit' } });
    });
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    const frame = page.locator('.file-detail-frame');
    const picture = page.locator('.file-detail-panel-current img.file-detail-media');
    await expect(picture).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    const doubleTap = async () => {
      const box = await picture.boundingBox();
      if (!box) throw new Error('No picture to tap');
      await picture.dispatchEvent('dblclick', { clientX: box.x + box.width / 2, clientY: box.y + box.height / 2 });
    };
    await doubleTap();
    await expect(frame).toHaveClass(/is-fullscreen/);
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await doubleTap();
    await expect(frame).not.toHaveClass(/is-fullscreen/);

    // Two real taps, with the dblclick Chromium makes of them dropped: iOS does not reliably send one.
    await page.evaluate(() => window.addEventListener('dblclick', (event) => event.stopPropagation(), true));
    const tapTwice = async () => {
      const box = await picture.boundingBox();
      if (!box) throw new Error('No picture to tap');
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
      await page.touchscreen.tap(x, y);
      await page.touchscreen.tap(x, y);
    };
    // A tap during the view transition lands on the page, not the picture.
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await tapTwice();
    await expect(frame).toHaveClass(/is-fullscreen/);
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await tapTwice();
    await expect(frame).not.toHaveClass(/is-fullscreen/);
  });

  test('with Double tap in fullscreen set to Zoom, a double tap enters fullscreen, the next zooms on the tapped spot and a third zooms back out', async ({ page }) => {
    // Only this page sees the setting: the database is shared with tests running alongside.
    await page.route('**/settings/extra', async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, json: { ...(await response.json()), doubleTap: 'zoom' } });
    });
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    const frame = page.locator('.file-detail-frame');
    const wrap = page.locator('.file-detail-panel-current .file-detail-media-wrap');
    const picture = page.locator('.file-detail-panel-current img.file-detail-media');
    await expect(picture).toBeVisible();
    const settled = () => expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await settled();
    // Real taps, with Chromium's dblclick dropped: iOS does not reliably send one.
    await page.evaluate(() => window.addEventListener('dblclick', (event) => event.stopPropagation(), true));
    const tapTwice = async (x: number, y: number) => {
      await page.touchscreen.tap(x, y);
      await page.touchscreen.tap(x, y);
    };
    const before = (await picture.boundingBox())!;
    await tapTwice(before.x + before.width / 2, before.y + before.height / 2);
    await expect(frame).toHaveClass(/is-fullscreen/);
    await settled();
    await expect(wrap).not.toHaveClass(/is-zoomed/);

    const box = (await picture.boundingBox())!;
    await tapTwice(box.x + box.width * 0.75, box.y + box.height / 2);
    await expect(wrap).toHaveClass(/is-zoomed/);
    await settled();
    // The spot three quarters across the picture stays under the finger.
    const spot = await picture.evaluate((media) => {
      const drawn = media.getBoundingClientRect();
      const holder = media.parentElement!.getBoundingClientRect();
      return {
        zoomedAt: drawn.left + drawn.width * 0.75,
        restingAt: holder.left + holder.width / 2 + media.clientWidth * 0.25,
        scale: drawn.width / media.clientWidth
      };
    });
    expect(spot.scale).toBeCloseTo(2.5, 1);
    expect(Math.abs(spot.zoomedAt - spot.restingAt)).toBeLessThan(2);

    const zoomedBox = (await wrap.boundingBox())!;
    await tapTwice(zoomedBox.x + zoomedBox.width / 2, zoomedBox.y + zoomedBox.height / 2);
    await expect(wrap).not.toHaveClass(/is-zoomed/);
    await expect(frame).toHaveClass(/is-fullscreen/);
  });

  test('fullscreen grows the picture from where it was and shrinks it back, without a jump or a stretch', async ({ page }) => {
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    const picture = page.locator('.file-detail-panel-current img.file-detail-media');
    await expect(picture).toBeVisible();
    const settled = () => expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    await settled();
    // The drawn picture (object-fit: contain) on every frame, transform included.
    const record = () => page.evaluate(() => {
      const samples: { left: number; top: number; width: number; height: number }[] = [];
      (window as unknown as { samples: typeof samples }).samples = samples;
      const tick = () => {
        const media = document.querySelector<HTMLImageElement>('.file-detail-panel-current img.file-detail-media');
        if (media) {
          const box = media.getBoundingClientRect();
          const scale = Math.min(box.width / media.naturalWidth, box.height / media.naturalHeight);
          const width = media.naturalWidth * scale;
          const height = media.naturalHeight * scale;
          samples.push({ left: box.left + (box.width - width) / 2, top: box.top + (box.height - height) / 2, width, height });
        }
        if (samples.length < 120) requestAnimationFrame(tick);
      };
      tick();
    });
    const samples = () => page.evaluate(() => (window as unknown as { samples: { left: number; top: number; width: number; height: number }[] }).samples);
    const check = async (growing: boolean) => {
      await settled();
      const seen = await samples();
      const [from] = seen;
      const to = seen.at(-1)!;
      expect(growing ? to.width > from.width : to.width < from.width).toBe(true);
      // It travels through sizes in between rather than appearing at the end.
      const between = seen.filter((box) => Math.abs(box.width - from.width) > 1 && Math.abs(box.width - to.width) > 1);
      expect(between.length).toBeGreaterThanOrEqual(4);
      for (let index = 1; index < seen.length; index += 1) {
        // Never back past where it was going: the reported "zoomed backwards" open.
        const change = seen[index].width - seen[index - 1].width;
        expect(growing ? change : -change).toBeGreaterThanOrEqual(-0.5);
        // No jump on the way.
        expect(Math.abs(seen[index].top - seen[index - 1].top)).toBeLessThan(80);
        // One scale for both sides.
        expect(Math.abs(seen[index].width / seen[index].height - from.width / from.height)).toBeLessThan(0.02);
      }
    };
    await record();
    await page.locator('.file-detail-panel-current .file-detail-fullscreen-btn').tap();
    await check(true);
    await record();
    await page.getByRole('button', { name: 'Exit fullscreen', exact: true }).tap();
    await check(false);
    // The browser's Back leaves fullscreen the same way.
    await page.locator('.file-detail-panel-current .file-detail-fullscreen-btn').tap();
    await settled();
    await record();
    await page.goBack();
    await check(false);
  });

  test('the thumbnail stands in while the picture loads and is gone once it has', async ({ page }) => {
    // The original arrives late, so the thumbnail under it can be seen standing in.
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    await page.route('**/files/*/content*', async (route) => {
      await held;
      await route.continue();
    });
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    const wrap = page.locator('.file-detail-panel-current .file-detail-media-wrap');
    const poster = () => wrap.evaluate((element) => {
      const style = getComputedStyle(element, '::before');
      return style.display === 'none' ? 'none' : style.backgroundImage;
    });
    await expect.poll(poster).toContain('url(');
    release();
    await expect(wrap.locator('img')).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
    // Once the picture is in, the thumbnail under it has no use, and it would show as a second
    // copy behind the picture while fullscreen grows it.
    await expect.poll(poster).toBe('none');
  });

  test('a pinch zooms only the fullscreen picture, a finger moves around it, and exit stays on screen', async ({ page }) => {
    await page.goto('/app/gallery');
    await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').tap();
    await page.getByRole('button', { name: 'View fullscreen', exact: true }).tap();
    const frame = page.locator('.file-detail-frame.is-fullscreen');
    const wrap = frame.locator('.file-detail-panel-current .file-detail-media-wrap');
    await expect(wrap.locator('img')).toBeVisible();
    // Votes, arrows, back and the actions menu stay out of fullscreen.
    await expect(frame.getByRole('button')).toHaveCount(1);
    const exit = frame.getByRole('button', { name: 'Exit fullscreen', exact: true });
    const fileId = new URL(page.url()).searchParams.get('fileId');
    const box = await wrap.boundingBox();
    if (!box) throw new Error('No media to zoom');
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    // A tap on the picture itself is not a tap on the letterboxing.
    await page.touchscreen.tap(x, y);
    await page.waitForTimeout(400);
    await expect(frame).toHaveCount(1);
    const zoom = () => wrap.evaluate((element) => (element as HTMLElement).style.getPropertyValue('--file-detail-zoom'));
    let before: string;
    const input = await page.context().newCDPSession(page);
    try {
      await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: x - 30, y, id: 1 }, { x: x + 30, y, id: 2 }] });
      for (const spread of [60, 90, 120]) {
        await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x - spread, y, id: 1 }, { x: x + spread, y, id: 2 }] });
      }
      await input.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      await expect(wrap).toHaveClass(/is-zoomed/);
      // The app scaled the picture, not the browser the page.
      expect(await page.evaluate(() => window.visualViewport?.scale)).toBe(1);
      await expect(exit).toBeInViewport({ ratio: 1 });
      before = await zoom();
      await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
      for (const step of [30, 60, 90]) {
        await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x - step, y }] });
      }
      // Held still before lifting: a lift at speed is a fling, and Chromium
      // swallows the next tap as the one that stops it.
      await page.waitForTimeout(300);
      await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x - 90, y: y + 1 }] });
      await input.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    } finally {
      await input.detach();
    }
    await expect.poll(zoom).not.toBe(before);
    await page.waitForTimeout(400);
    expect(new URL(page.url()).searchParams.get('fileId')).toBe(fileId);
    await exit.tap();
    await expect(page.locator('.file-detail-frame')).not.toHaveClass(/is-fullscreen/);
  });
});

test('the fullscreen button is shown without hover, focus or a touch', async ({ page }) => {
  await page.goto('/app/gallery');
  await page.locator('[data-test-id="file-card"][aria-label*="landscape.png"]').click();
  await page.mouse.move(0, 0);
  const button = page.locator('.file-detail-panel-current .file-detail-fullscreen-btn');
  await page.clock.install();
  await page.clock.fastForward(4_250);
  await expect(button).toHaveCSS('opacity', '1');
  await expect(button).toHaveCSS('pointer-events', 'auto');
});
