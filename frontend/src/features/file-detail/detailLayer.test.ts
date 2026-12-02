import { expect, it } from 'vitest';

import { fileLayerMedia, layerClass, mediaWrapClass, mediaWrapStyle } from './detailLayer';

import { API_BASE, type FileItem } from '@/api';

const picture = fileLayerMedia({ id: 'f', mediaType: 'IMAGE', width: 300, height: 200, thumbUrl: '/thumbs/a b.jpg' } as FileItem);
const video = fileLayerMedia({ id: 'v', mediaType: 'VIDEO', width: null, height: null, thumbUrl: null } as unknown as FileItem);

it('marks the open panel and each neighbour as an inert preview', () => {
  expect(layerClass(picture, null)).toBe('file-detail-panel file-detail-panel-current file-detail-layer text-foreground');
  expect(layerClass(video, 'next')).toBe(
    'file-detail-panel file-detail-panel-preview file-detail-panel-next file-detail-layer file-detail-preview-shell text-foreground is-video'
  );
});

it('gives fullscreen, zoom and the measured shape to the open file only', () => {
  const on = { fullscreen: true, zoomed: true, shapeLoaded: true };
  expect(mediaWrapClass(picture, { active: true, ...on })).toBe(
    'file-detail-media-wrap is-fullscreen is-zoomed is-media-loaded'
  );
  expect(mediaWrapClass(picture, { active: false, ...on })).toBe('file-detail-media-wrap');
  expect(mediaWrapClass(video, { active: true, ...on })).toBe('file-detail-media-wrap is-fullscreen is-zoomed is-shape-guessed');
});

it('reserves the measured shape, then the stored one, then 4 / 3', () => {
  expect(mediaWrapStyle(picture, { zoom: 'scale(2)', aspect: '3 / 1' })).toEqual({
    '--file-detail-zoom': 'scale(2)',
    '--file-detail-poster': `url("${encodeURI(`${API_BASE}/thumbs/a b.jpg`)}")`,
    '--file-detail-aspect': '3 / 1'
  });
  expect(mediaWrapStyle(picture, null)).toMatchObject({ '--file-detail-zoom': 'none', '--file-detail-aspect': '300 / 200' });
  expect(mediaWrapStyle(video, { zoom: undefined, aspect: null })).toMatchObject({
    '--file-detail-poster': 'none',
    '--file-detail-aspect': '4 / 3'
  });
});
