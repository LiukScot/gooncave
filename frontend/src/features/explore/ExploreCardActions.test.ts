import { expect, it } from 'vitest';

import { favoriteHint } from './ExploreCardActions';

it('says what a press of the heart does, or why it cannot', () => {
  expect(favoriteHint('e621', true, false)).toBe('Favorite and save to your library now');
  expect(favoriteHint('e621', true, true)).toBe('Remove from favorites and delete the saved copy');
  expect(favoriteHint('e621', false, true)).toMatch(/^Favorites are unavailable for e621\./);
});
