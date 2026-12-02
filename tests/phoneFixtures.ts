import type { ExplorePost } from '../frontend/src/api';

import { expect, type Page, videoFixture } from './helpers';

export const PHONE = {
  hasTouch: true,
  isMobile: true,
  viewport: { width: 375, height: 812 },
  launchOptions: {
    args: ['--blink-settings=primaryHoverType=1,availableHoverTypes=1,primaryPointerType=2,availablePointerTypes=2']
  }
};

/** `video` true, or the size of the video to serve (the posts still say 640×480). */
export async function openExplore(page: Page, video: boolean | string = false, description: string | null = null) {
  const posts: ExplorePost[] = ['1', '2'].map((id) => ({
    remoteId: id, siteId: 'fixture', siteName: 'Fixture', engine: 'e621',
    previewUrl: '/favicon.png', sampleUrl: null,
    fileUrl: video ? `${new URL(page.url()).origin}/overlay-fixture.mp4` : '/favicon.png',
    width: 640, height: 480, score: 0, rating: null, md5: null, createdAt: null,
    tags: [{ tag: 'fixture_artist', category: 'artist' }], favCount: null, uploader: null,
    fileExt: video ? 'mp4' : 'png', fileSize: null, favorited: false, voted: null,
    sourceUrl: `https://fixture.invalid/posts/${id}`, parentId: null, hasChildren: false, poolIds: []
  }));
  if (video) {
    const clip = videoFixture(typeof video === 'string' ? video : undefined);
    await page.route('**/overlay-fixture.mp4', (route) => route.fulfill({ contentType: 'video/mp4', body: clip }));
  }
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'e621', baseUrl: 'https://fixture.invalid',
    enabled: true, username: 'fixture', hasApiKey: true, hasSessionCookie: false,
    engineCredentialSchema: 'username_api_key', sortOrder: 0
  }] } }));
  await page.route('**/explore/posts?*', (route) => route.fulfill({ json: { posts, siteErrors: [], sites: ['fixture'] } }));
  await page.route(/\/explore\/post(?:-tags|-text|-relations|-pools)?\?/, (route) => route.fulfill({ json: {
    post: posts[0], tags: posts[0].tags, title: null, description, parent: null, children: [], pools: []
  } }));
  await page.goto('/app/explore');
  await page.getByRole('button', { name: 'Open post 1 from Fixture', exact: false }).click({ position: { x: 8, y: 8 } });
  await expect(page.locator('.file-detail-panel-current')).toBeVisible();
}

export async function swipeNext(page: Page, on = page.locator('.file-detail-panel-current .file-detail-media')) {
  const media = await on.boundingBox();
  if (!media) throw new Error('No media to swipe');
  const y = media.y + media.height / 2;
  const width = page.viewportSize()?.width ?? media.width;
  const right = Math.min(media.x + media.width * 0.85, width - 20);
  const left = Math.max(media.x + media.width * 0.15, 20);
  const input = await page.context().newCDPSession(page);
  try {
    await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: right, y }] });
    await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: (left + right) / 2, y }] });
    await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: left, y }] });
    await input.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  } finally {
    await input.detach();
  }
}
