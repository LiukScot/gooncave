import { expect, openFirstTile, test, waitForAnimations, type Page, waitForPaint } from './helpers';

test.use({ hasTouch: true, isMobile: true, viewport: { width: 375, height: 812 } });

/** Drags from the edge and holds. The answer lifts the finger. */
async function dragFromEdge(page: Page, distance: number) {
  const cdp = await page.context().newCDPSession(page);
  const touch = (type: string, x: number) =>
    cdp.send('Input.dispatchTouchEvent', {
      type,
      touchPoints: type === 'touchEnd' ? [] : [{ x, y: 400 }]
    });
  await touch('touchStart', 4);
  for (let x = 4; x <= distance; x += 12) {
    await touch('touchMove', x);
    // slower than a flick, so only the distance decides
    await page.waitForTimeout(40);
  }
  return () => touch('touchEnd', distance);
}

async function swipeFromEdge(page: Page, distance: number) {
  const release = await dragFromEdge(page, distance);
  await release();
}

async function openFirstFile(page: Page) {
  await page.goto('/app/gallery');
  await openFirstTile(page);
  await expect(page).toHaveURL(/fileId=/);
  await waitForAnimations(page);
}

test('a swipe from the left edge past a third of the width leaves the file', async ({ page }) => {
  await openFirstFile(page);
  await swipeFromEdge(page, 220);
  await expect(page).not.toHaveURL(/fileId=/);
  await expect(page.locator('.gallery-thumb').first()).toBeVisible();
});

test('a file can still be swiped away after a short swipe let it stay', async ({ page }) => {
  await openFirstFile(page);
  const url = page.url();
  await swipeFromEdge(page, 60);
  await waitForAnimations(page);
  expect(page.url()).toBe(url);
  await expect(page.locator('.file-detail-frame')).toBeVisible();
  await swipeFromEdge(page, 220);
  await expect(page).not.toHaveURL(/fileId=/);
});

test('a swipe that starts away from the edge does not leave the file', async ({ page }) => {
  await openFirstFile(page);
  const url = page.url();
  await touchDrag(page, [200, 300], [360, 300]);
  await waitForAnimations(page);
  expect(page.url()).toBe(url);
});

async function touchDrag(page: Page, from: [number, number], to: [number, number]) {
  const cdp = await page.context().newCDPSession(page);
  const steps = 12;
  const point = (i: number) => ({
    x: from[0] + ((to[0] - from[0]) * i) / steps,
    y: from[1] + ((to[1] - from[1]) * i) / steps
  });
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [point(0)] });
  for (let i = 1; i <= steps; i += 1) {
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [point(i)] });
  }
  await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
}

async function openAppearance(page: Page) {
  await page.setViewportSize({ width: 375, height: 420 });
  await page.goto('/app/settings');
  await page.getByRole('link', { name: /appearance/i }).first().click();
  await expect(page).toHaveURL(/settings\/appearance/);
  await waitForAnimations(page);
}

test('scrolling a Settings page with a thumb that starts at the edge and drifts sideways still scrolls', async ({ page }) => {
  await openAppearance(page);
  await touchDrag(page, [10, 380], [34, 120]);
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(40);
  await waitForAnimations(page);
  await expect(page).toHaveURL(/settings\/appearance/);
});

test('a Settings page scrolls after a short swipe from the edge let it stay', async ({ page }) => {
  await openAppearance(page);
  await swipeFromEdge(page, 60);
  await waitForAnimations(page);
  await expect(page).toHaveURL(/settings\/appearance/);
  await touchDrag(page, [200, 380], [200, 120]);
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(40);
});

test('opening a Settings page slides it in', async ({ page }) => {
  await page.goto('/app/settings');
  await waitForAnimations(page);
  // the animation lasts 400ms, so every frame is recorded instead of sampled
  await page.evaluate(() => {
    const seen = new Set<string>();
    (window as unknown as { __animations: Set<string> }).__animations = seen;
    const record = () => {
      for (const animation of document.documentElement.getAnimations({ subtree: true })) {
        seen.add((animation as CSSAnimation).animationName);
      }
      requestAnimationFrame(record);
    };
    record();
  });
  await page.getByRole('link', { name: /appearance/i }).first().click();
  await expect
    .poll(() => page.evaluate(() => [...(window as unknown as { __animations: Set<string> }).__animations]))
    .toContain('ios-push-in');
});

test('a swipe from the edge finishes when the touched element leaves the page', async ({ page }) => {
  await page.goto('/app/settings');
  await page.getByRole('link', { name: /appearance/i }).first().click();
  await expect(page).toHaveURL(/settings\/appearance/);
  await waitForAnimations(page);
  // The page under the thumb is removed as soon as the swipe goes back, and
  // a touch keeps reporting to the element it started on.
  await page.evaluate(() => {
    const strip = document.createElement('div');
    strip.style.cssText = 'position:fixed;inset:0 auto 0 0;width:24px;z-index:2147483000';
    document.querySelector('.page-chrome')?.appendChild(strip);
  });
  await swipeFromEdge(page, 220);
  await expect(page).toHaveURL(/\/app\/settings\/?$/);
  await waitForAnimations(page);
  // a new swipe is not refused by a gesture that never ended
  await page.getByRole('link', { name: /appearance/i }).first().click();
  await expect(page).toHaveURL(/settings\/appearance/);
  await waitForAnimations(page);
  await swipeFromEdge(page, 220);
  await expect(page).toHaveURL(/\/app\/settings\/?$/);
});

test('a swipe back that takes the reader out of Settings finishes on release', async ({ page }) => {
  await page.goto('/app/gallery');
  await expect(page.locator('.gallery-thumb').first()).toBeVisible();
  // Reached from outside Settings, so going back unmounts the Settings layout under the finger.
  await page.evaluate(() => window.history.pushState({}, '', '/app/settings/appearance'));
  await expect(page.getByRole('heading', { name: /appearance/i }).first()).toBeVisible();
  await waitForAnimations(page);
  await swipeFromEdge(page, 220);
  await expect(page).toHaveURL(/\/app\/gallery/);
  await waitForAnimations(page);
  await openFirstTile(page);
  await expect(page).toHaveURL(/fileId=/);
});

test('a later swipe back still works when a transition never reports its end', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(Animation.prototype, 'finished', { get: () => new Promise(() => undefined) });
  });
  await page.goto('/app/settings');
  await page.getByRole('link', { name: /appearance/i }).first().click();
  await expect(page).toHaveURL(/settings\/appearance/);
  await waitForAnimations(page);
  await swipeFromEdge(page, 220);
  await expect(page).toHaveURL(/\/app\/settings\/?$/);
  await waitForAnimations(page);
  await page.getByRole('link', { name: /appearance/i }).first().click();
  await expect(page).toHaveURL(/settings\/appearance/);
  // The stalled swipe gives up after a timeout of its own; until then a new one is refused.
  await expect(async () => {
    await swipeFromEdge(page, 220);
    await expect(page).toHaveURL(/\/app\/settings\/?$/, { timeout: 500 });
  }).toPass();
});

test('a picture swipe settles when the touched element leaves the page', async ({ page }) => {
  await openFirstFile(page);
  // The preview becomes the full picture, or a control fades out, while the finger is down.
  await page.evaluate(() => {
    const strip = document.createElement('div');
    strip.id = 'touched';
    strip.style.cssText = 'position:fixed;left:150px;top:200px;width:100px;height:200px;z-index:2147483000';
    document.querySelector('.file-detail-frame')?.appendChild(strip);
  });
  const cdp = await page.context().newCDPSession(page);
  const touch = (type: string, x: number) =>
    cdp.send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y: 300 }] });
  await touch('touchStart', 200);
  for (let x = 190; x >= 160; x -= 10) await touch('touchMove', x);
  await expect(page.locator('.file-detail-track')).not.toHaveAttribute('style', /\+ 0px/);
  await page.evaluate(() => document.getElementById('touched')?.remove());
  await waitForPaint(page);
  await touch('touchEnd', 160);
  await expect(page.locator('.file-detail-track')).toHaveAttribute('style', /\+ 0px/);
  expect(await page.evaluate(() => document.body.style.overflow)).not.toBe('hidden');
});

const relatedPost = '.file-detail-relation:not(.is-current):not(.is-pending)';

const fixturePost = (id: string, extra: Record<string, unknown> = {}) => ({
  remoteId: id, siteId: 'fixture', siteName: 'Fixture', engine: 'e621',
  previewUrl: '/favicon.png', sampleUrl: null, fileUrl: '/favicon.png',
  width: 640, height: 480, score: 0, rating: null, md5: null, createdAt: null,
  tags: [], favCount: null, uploader: null, fileExt: 'png', fileSize: null,
  favorited: false, voted: null, sourceUrl: `https://fixture.invalid/posts/${id}`,
  parentId: null, hasChildren: false, poolIds: [], ...extra
});

async function mockBooru(page: Page) {
  const related = [
    { ...fixturePost('9'), isParent: true, isCurrent: false, localFileId: null },
    { ...fixturePost('1', { parentId: '9' }), isParent: false, isCurrent: true, localFileId: null }
  ];
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'e621', baseUrl: 'https://fixture.invalid',
    enabled: true, username: 'fixture', hasApiKey: true, hasSessionCookie: false,
    engineCredentialSchema: 'username_api_key', sortOrder: 0
  }] } }));
  await page.route('**/explore/posts?*', (route) => route.fulfill({ json: {
    posts: [fixturePost('1', { parentId: '9' }), fixturePost('2')], siteErrors: [], sites: ['fixture']
  } }));
  await page.route(/\/explore\/post(?:-tags|-text|-pools)?\?/, (route) => route.fulfill({ json: {
    post: fixturePost('1'), tags: [], title: null, description: null, parent: null, children: [], pools: []
  } }));
  await page.route('**/explore/post-relations?*', (route) => route.fulfill({ json: { posts: related } }));
  await page.route('**/files/*/relations', (route) => route.fulfill({ json: { posts: related } }));
  await page.route('**/explore/pool?*', (route) => route.fulfill({ json: {
    poolId: '7', siteId: 'fixture', siteName: 'Fixture', name: 'Fixture pool', postCount: 2, page: 1, pageSize: 50,
    posts: [
      { ...fixturePost('1', { parentId: '9' }), localFileId: null, position: 1 },
      { ...fixturePost('2'), localFileId: null, position: 2 }
    ],
    postIds: ['1', '2']
  } }));
}

/** The page it returns to shows under the finger, a short swipe keeps the post, and a long one leaves it. */
async function expectSwipeBackCloses(page: Page, postUrl: RegExp, leavesTo: RegExp) {
  await waitForAnimations(page);
  const release = await dragFromEdge(page, 64);
  await expect(page).toHaveURL(leavesTo);
  await release();
  await waitForAnimations(page);
  await expect(page).toHaveURL(postUrl);
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  await waitForAnimations(page);
  await swipeFromEdge(page, 220);
  await expect(page).toHaveURL(leavesTo);
  await waitForAnimations(page);
  await expect(page.locator('.file-detail-panel-current')).toHaveCount(0);
}

test('a swipe back closes a pool page and returns to the pool', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/pool?site=fixture&pool=7');
  await page.getByRole('button', { name: /Open page 1 of the pool/ }).click();
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  await expectSwipeBackCloses(page, /post=fixture/, /\/app\/pool/);
  await expect(page.getByRole('button', { name: /Open page 1 of the pool/ })).toBeVisible();
});

test('a swipe back on a pool leads to the grid it was opened from, under the finger', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/explore');
  await page.goto('/app/pool?site=fixture&pool=7');
  const grid = page.getByRole('button', { name: /Open page 1 of the pool/ });
  await expect(grid).toBeVisible();
  await waitForAnimations(page);
  // Held mid-way: the page it returns to is already there.
  const release = await dragFromEdge(page, 64);
  await expect(page).toHaveURL(/\/app\/explore/);
  await release();
  await waitForAnimations(page);
  // A short swipe keeps the pool.
  await expect(page).toHaveURL(/\/app\/pool/);
  await expect(grid).toBeVisible();
  await waitForAnimations(page);
  await swipeFromEdge(page, 220);
  await waitForAnimations(page);
  await expect(page).toHaveURL(/\/app\/explore/);
  await expect(grid).toHaveCount(0);
});

test('a short swipe on a pool page adds no step to the way back', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/pool?site=fixture&pool=7');
  await page.getByRole('button', { name: /Open page 1 of the pool/ }).click();
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  await waitForAnimations(page);
  await swipeFromEdge(page, 60);
  await waitForAnimations(page);
  await expect(page).toHaveURL(/post=fixture/);
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/\/app\/pool/);
});

test('a short swipe on a related post keeps the place in the pool', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/pool?site=fixture&pool=7');
  await page.getByRole('button', { name: /Open page 1 of the pool/ }).click();
  const next = page.locator('.file-detail-panel-current [aria-label="Next"]');
  await expect(next).toBeEnabled();
  await page.locator(relatedPost).click();
  await expect(page).toHaveURL(/post=fixture(%3A|:)9/);
  await waitForAnimations(page);
  await swipeFromEdge(page, 60);
  await waitForAnimations(page);
  await expect(page).toHaveURL(/post=fixture(%3A|:)9/);
  await expect(next).toBeEnabled();
});

test('a swipe back closes a related post opened from Explore', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/explore');
  await page.getByRole('button', { name: 'Open post 1 from Fixture', exact: false }).click({ position: { x: 8, y: 8 } });
  await page.locator(relatedPost).click();
  await expect(page).toHaveURL(/post=fixture(%3A|:)9/);
  await expectSwipeBackCloses(page, /post=fixture(%3A|:)9/, /\/app\/explore(?!.*post=)/);
});

test('a swipe back closes a related post opened from the Gallery', async ({ page }) => {
  await mockBooru(page);
  await openFirstFile(page);
  await page.locator(relatedPost).click();
  await expect(page).toHaveURL(/post=fixture(%3A|:)9/);
  await expectSwipeBackCloses(page, /post=fixture(%3A|:)9/, /\/app\/gallery(?!.*fileId=)/);
  await expect(page.locator('.gallery-thumb').first()).toBeVisible();
});

test('a swipe back closes a post opened from a link pasted in Gallery search', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/gallery');
  await page.locator('.search-lens').click();
  await page.locator('#gallery-tag-search').fill('https://fixture.invalid/posts/1');
  await page.locator('#gallery-tag-search').press('Enter');
  await expect(page).toHaveURL(/post=fixture/);
  // The short swipe it starts with must not take the gallery off the way back.
  await expectSwipeBackCloses(page, /post=fixture/, /\/app\/gallery/);
});

test('a swipe back closes a file opened directly from its link', async ({ page }) => {
  await openFirstFile(page);
  await page.reload();
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  await expectSwipeBackCloses(page, /fileId=/, /\/app\/gallery(?!.*fileId=)/);
  await expect(page.locator('.gallery-thumb').first()).toBeVisible();
});

test('a swipe back closes an Explore post opened directly from its link', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/explore');
  await page.getByRole('button', { name: 'Open post 1 from Fixture', exact: false }).click({ position: { x: 8, y: 8 } });
  await expect(page).toHaveURL(/post=fixture/);
  await page.reload();
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
  await expectSwipeBackCloses(page, /post=fixture/, /\/app\/explore(?!.*post=)/);
});

test('a swipe from the edge stays in a fullscreen pool page', async ({ page }) => {
  await mockBooru(page);
  await page.goto('/app/pool?site=fixture&pool=7');
  await page.getByRole('button', { name: /Open page 1 of the pool/ }).click();
  await page.locator('.file-detail-panel-current .file-detail-fullscreen-btn').click();
  await expect(page.locator('.file-detail-media-wrap.is-fullscreen')).toBeVisible();
  await waitForAnimations(page);
  await swipeFromEdge(page, 220);
  await waitForAnimations(page);
  await expect(page).toHaveURL(/post=fixture/);
  await expect(page.locator('.file-detail-media-wrap.is-fullscreen')).toBeVisible();
});

test('a parent post favorited from its child still shows the favorite after leaving Explore and coming back', async ({ page }) => {
  await mockBooru(page);
  // A site whose credentials let it favorite.
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'e621', baseUrl: 'https://fixture.invalid',
    enabled: true, username: 'fixture', hasApiKey: true, hasSessionCookie: false,
    engineCredentialSchema: 'username+apikey', sortOrder: 0
  }] } }));
  // The core answers the strip from a copy of the site's group, with the favorite made here since.
  let favorited = false;
  await page.route('**/explore/favorite', (route) => {
    favorited = true;
    return route.fulfill({ json: { ok: true, fileId: 'fixture-file', voteError: null } });
  });
  await page.route('**/explore/post-relations?*', (route) => route.fulfill({ json: { posts: [
    { ...fixturePost('9', { favorited, libraryFileId: favorited ? 'fixture-file' : null }), isParent: true, isCurrent: false, localFileId: null },
    { ...fixturePost('1', { parentId: '9' }), isParent: false, isCurrent: true, localFileId: null }
  ] } }));
  await page.goto('/app/explore');
  const openChild = async () => {
    await page.getByRole('button', { name: 'Open post 1 from Fixture', exact: false }).click();
    await page.locator(relatedPost).click();
    await expect(page).toHaveURL(/post=fixture(%3A|:)9/);
  };
  await openChild();
  const actions = page.getByRole('group', { name: 'Post actions' });
  await actions.getByRole('button', { name: 'Favorite', exact: true }).click();
  await expect(actions.getByRole('button', { name: 'Unfavorite', exact: true })).toBeVisible();

  // Explore unmounts, and its results and the related strip come back from what was kept.
  // The related post replaced the child's entry, so one step closes the post.
  await page.goBack();
  await expect(page).toHaveURL(/\/app\/explore(?!.*post=)/);
  await page.getByRole('button', { name: 'Open menu' }).click();
  await page.getByRole('link', { name: 'Library' }).click();
  await expect(page).toHaveURL(/\/app\/gallery/);
  await page.goBack();
  await expect(page).toHaveURL(/\/app\/explore/);
  await openChild();
  await expect(actions.getByRole('button', { name: 'Unfavorite', exact: true })).toBeVisible();
});
