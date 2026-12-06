import type { ExplorePost } from '../frontend/src/api';

import { expect, test, thumbnailablePng } from './helpers';

const POST_COUNT = 40;
// The time is the contract: a load that starts by itself does so within this window.
const WATCH_MS = 2_000;

test('opening the last post from the grid and going back does not load the next page', async ({ page }) => {
  const postsOf = (page: number): ExplorePost[] => Array.from({ length: POST_COUNT }, (_, n) => (page - 1) * POST_COUNT + n).map((index) => ({
    remoteId: String(index + 1), siteId: 'fixture', siteName: 'Fixture', engine: 'e621',
    previewUrl: `https://img.fixture.invalid/${index + 1}.png`, sampleUrl: null, fileUrl: null,
    width: 100, height: 100, score: 0, rating: null, md5: null, createdAt: null,
    tags: [], favCount: null, uploader: null, fileExt: 'png', fileSize: null, favorited: false, voted: null,
    sourceUrl: `https://fixture.invalid/posts/${index + 1}`, parentId: null, hasChildren: false, poolIds: []
  }));
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'e621', baseUrl: 'https://fixture.invalid',
    enabled: true, username: 'fixture', hasApiKey: true, hasSessionCookie: false,
    engineCredentialSchema: 'username_api_key', sortOrder: 0
  }] } }));
  const pages: string[] = [];
  await page.route('**/explore/posts?*', (route) => {
    pages.push(route.request().url());
    return route.fulfill({ json: { posts: postsOf(pages.length), siteErrors: [], sites: ['fixture'], hasMore: true } });
  });
  await page.route('https://img.fixture.invalid/**', (route) =>
    route.fulfill({ contentType: 'image/png', body: Buffer.from(thumbnailablePng, 'base64') }));
  await page.goto('/app/explore');
  const cards = page.locator('[data-test-id="explore-card"]');
  await expect(cards.first()).toBeVisible();
  await expect(page.getByRole('button', { name: 'Load more' })).toBeVisible();
  const asked = pages.length;

  await cards.last().click();
  await expect(page.getByRole('button', { name: 'Back to explore' })).toBeVisible();
  await page.waitForTimeout(WATCH_MS);
  expect(pages.length, 'while the post is open').toBe(asked);
  await page.getByRole('button', { name: 'Back to explore' }).click();
  await expect(cards.first()).toBeVisible();
  await page.waitForTimeout(WATCH_MS);
  expect(pages.length).toBe(asked);
});
