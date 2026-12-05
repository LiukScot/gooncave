import { markRead, startFakeBooru, type FakeBooru } from './fakeBooru';
import { expect, test } from './helpers';

const SITES = ['one', 'two', 'three', 'four'];
const POSTS_PER_SITE = 1_000;
// The reader has seen the newest posts of every site: more than one load used to get through.
const READ_PER_SITE = 600;
const SHOWN_PER_LOAD = 40;

test('Unread only shows a full page, and the next one, when the newest posts of every site are read', async ({ page }) => {
  await page.addInitScript(() => window.localStorage.setItem('imagesearch.unreadOnly.explore', '1'));
  const ids = Array.from({ length: POSTS_PER_SITE }, (_, index) => POSTS_PER_SITE - index);
  const sites: FakeBooru[] = [];
  try {
    for (const name of SITES) {
      const site = await startFakeBooru(page, name, ids.map((id) => ({ id })));
      sites.push(site);
      await markRead(page, site.siteId, ids.slice(0, READ_PER_SITE));
    }
    const asked = () => sites.reduce((count, site) => count + site.pagesAsked.length, 0);

    await page.goto('/app/explore');
    const cards = page.getByRole('button', { name: /^Open post / });
    await expect(cards).toHaveCount(SHOWN_PER_LOAD);
    // Seven pages of a hundred posts get each site past its read posts.
    for (const site of sites) expect(site.pagesAsked.length).toBeLessThanOrEqual(7);

    const before = asked();
    await page.getByRole('button', { name: 'Load more' }).click();
    await expect(cards).toHaveCount(SHOWN_PER_LOAD * 2);
    expect(asked(), 'the posts already fetched are shown before the sites are asked again').toBe(before);
  } finally {
    for (const site of sites) await site.close();
  }
});

test('Load more in Subscriptions reads on past pages of read posts and says what it looks for', async ({ page }) => {
  await page.request.put('/settings/subscriptions/tags', { data: { tags: ['fixture_artist'] } });
  const post = (id: string) => ({
    remoteId: id, siteId: 'fixture', siteName: 'Fixture', engine: 'moebooru',
    previewUrl: '/favicon.png', sampleUrl: '/favicon.png', fileUrl: '/favicon.png',
    width: 100, height: 100, score: null, rating: null, md5: null, createdAt: null,
    tags: [{ tag: 'fixture_artist', category: 'artist' }], favCount: null, uploader: null,
    fileExt: 'png', fileSize: null, favorited: false, voted: null,
    sourceUrl: `https://fixture.invalid/post/show/${id}`, parentId: null, hasChildren: false, poolIds: []
  });
  await page.route('**/booru-sites', (route) => route.fulfill({ json: { sites: [{
    id: 'fixture', name: 'Fixture', engine: 'moebooru', baseUrl: 'https://fixture.invalid',
    enabled: true, username: null, hasApiKey: false, hasSessionCookie: false,
    engineCredentialSchema: 'none', sortOrder: 0
  }] } }));
  // The first page has one post; the core then finds only read posts until page 8. The first
  // load reads three pages, so Load more starts on page 3 and needs six.
  let releaseLast: () => void = () => undefined;
  const lastAsked = new Promise<void>((resolve) => { releaseLast = resolve; });
  await page.route('**/explore/subscriptions?*', async (route) => {
    const cursor = Number(new URL(route.request().url()).searchParams.get('cursor') ?? '0');
    if (cursor === 8) await lastAsked;
    const posts = cursor === 0 ? [post('1')] : cursor === 8 ? [post('2')] : [];
    await route.fulfill({ json: { posts, hasMore: true, nextCursor: String(cursor + 1), newestAt: null, siteErrors: [] } });
  });
  await page.route('**/explore/subscriptions/progress', (route) => route.fulfill({ json: { read: 0, total: 0, sites: ['Fixture'], slowSites: [], slowConnection: false } }));
  try {
    await page.goto('/app/explore?feed=subscribed');
    const cards = page.locator('[data-test-id="explore-card"]');
    await expect(cards).toHaveCount(1);
    await page.getByRole('button', { name: 'Load more' }).click();
    await expect(page.getByText('Looking for older Fixture posts…')).toBeVisible();
    releaseLast();
    await expect(cards).toHaveCount(2);
  } finally {
    releaseLast();
    await page.request.put('/settings/subscriptions/tags', { data: { tags: [] } });
  }
});
