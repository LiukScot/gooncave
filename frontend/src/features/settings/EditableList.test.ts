import { expect, it } from 'vitest';

import { putBack } from './EditableList';

it('puts an entry back ahead of the entry that followed it', () => {
  expect(putBack(['a', 'c'], ['a', 'b', 'c'], 'b')).toEqual(['a', 'b', 'c']);
});

it('keeps the changes made since the entry was removed', () => {
  expect(putBack(['a', 'd', 'c'], ['a', 'b', 'c'], 'b')).toEqual(['a', 'd', 'b', 'c']);
  expect(putBack([], ['a', 'b'], 'a')).toEqual(['a']);
});

it('puts an entry last when nothing that followed it is left', () => {
  expect(putBack(['a', 'x'], ['a', 'b', 'c'], 'c')).toEqual(['a', 'x', 'c']);
});

it('adds nothing when the entry is back already', () => {
  expect(putBack(['b', 'a'], ['a', 'b'], 'b')).toEqual(['b', 'a']);
});
