import assert from 'node:assert/strict';
import { test } from 'node:test';

import { compare } from './report.ts';

const runs = (metric: string, values: Array<number | null>) => values.map((value) => ({ import: { [metric]: value } }));

test('a stable count that grows is a problem', () => {
  assert.deepEqual(compare(runs('ffmpeg', [251, 251]), runs('ffmpeg', [502, 502])).problems,
    ['import ffmpeg: 251 on the base, 502 on this branch']);
});

test('a stable count that starts from zero is a problem', () => {
  assert.equal(compare(runs('ffmpeg', [0, 0]), runs('ffmpeg', [1, 1])).problems.length, 1);
});

test('a count that falls or stays the same is not a problem', () => {
  assert.deepEqual(compare(runs('ffmpeg', [251, 251]), runs('ffmpeg', [250, 250])).problems, []);
  assert.deepEqual(compare(runs('ffmpeg', [251, 251]), runs('ffmpeg', [251, 251])).problems, []);
});

test('a count that differs between rounds of the base is only reported', () => {
  for (const base of [[251, 252], [251]]) {
    const { problems, table } = compare(runs('ffmpeg', base), runs('ffmpeg', [300, 300]));
    assert.deepEqual(problems, []);
    assert.match(table, /unstable on the base: reported only/);
  }
});

test('a count that grows in every round is a problem even when it varies', () => {
  assert.deepEqual(compare(runs('ffmpeg', [250, 250]), runs('ffmpeg', [500, 501])).problems,
    ['import ffmpeg: 250 on the base, 500–501 on this branch']);
});

test('a count that does not grow in every round is only reported', () => {
  const { problems, table } = compare(runs('ffmpeg', [251, 251]), runs('ffmpeg', [251, 252]));
  assert.deepEqual(problems, []);
  assert.match(table, /not in every round: reported only/);
});

test('a time never fails the comparison', () => {
  assert.deepEqual(compare(runs('durationMs', [100, 100]), runs('durationMs', [900, 900])).problems, []);
});

test('a value missing from one build is not compared', () => {
  const { problems, table } = compare(runs('ffmpeg', [null, null]), runs('ffmpeg', [5, 5]));
  assert.deepEqual(problems, []);
  assert.match(table, /not compared/);
});
