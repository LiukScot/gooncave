import { expect, it } from 'vitest';

import { cardLabel, gridMedia, gridMotion } from './exploreCardMedia';

import { LIBRARY_SITE_ID, type ExplorePost } from '@/api';

const post = (extra: Partial<ExplorePost> = {}) =>
  ({
    siteId: 'e6', siteName: 'e621', remoteId: '7', engine: 'e621', score: 12,
    previewUrl: '/p.jpg', sampleUrl: '/s.jpg', fileUrl: '/f.png', fileExt: 'png',
    motionThumbnailUrl: null, libraryThumbUrl: null, ...extra
  }) as ExplorePost;
const shown = { online: true, resolvedUrl: null, animatedGifVisible: true, tall: false };

it('plays the site motion preview of a GIF over a still that is not the GIF', () => {
  const gif = post({ fileUrl: '/f.gif', fileExt: 'gif', motionThumbnailUrl: '/m.mp4', sampleUrl: '/f.gif' });
  expect(gridMedia(gif, shown)).toEqual({ remoteMotion: '/m.mp4', animatedGif: false, gridUrl: '/p.jpg' });
});

it('makes a motion preview from a GIF the core resolved, and none while offline', () => {
  const link = '/explore/media/file.gif?u=x';
  expect(gridMotion(post(), true, link).remoteMotion).toBe(`${link}&motion=1`);
  expect(gridMotion(post({ motionThumbnailUrl: '/m.mp4' }), false, link).remoteMotion).toBeNull();
});

it('shows a GIF without a preview as itself only while it is on screen', () => {
  const gif = post({ fileUrl: '/f.gif', fileExt: 'gif' });
  expect(gridMedia(gif, shown)).toMatchObject({ animatedGif: true, gridUrl: '/f.gif' });
  expect(gridMedia(gif, { ...shown, animatedGifVisible: false }).gridUrl).not.toBe('/f.gif');
});

it('prefers the library copy offline, a library preview, then a resolved file', () => {
  expect(gridMedia(post({ libraryThumbUrl: '/t.jpg' }), { ...shown, online: false }).gridUrl).toBe('/t.jpg');
  expect(gridMedia(post({ siteId: LIBRARY_SITE_ID, previewUrl: '/lib.jpg' }), shown).gridUrl).toBe('/lib.jpg');
  expect(gridMedia(post(), { ...shown, resolvedUrl: '/full.jpg' }).gridUrl).toBe('/full.jpg');
});

it('reads out the post, its video, reasons, relations and offline state', () => {
  expect(cardLabel(post(), { isVideo: false, reasons: null, related: false, unavailable: false })).toBe(
    'Open post 7 from e621, score 12'
  );
  expect(
    cardLabel(post({ siteId: LIBRARY_SITE_ID, siteName: 'Library' }), {
      isVideo: true,
      reasons: ['cat', 'dog'],
      related: true,
      unavailable: true
    })
  ).toBe('Open file from Library (video), subscribed for cat, dog, has related posts, cannot open while offline');
});
