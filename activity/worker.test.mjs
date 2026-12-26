import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import worker from './worker.mjs';

test('daily counts survive retries, linking, invalid reports and repeated cleanup', async t => {
  const sql = new DatabaseSync(':memory:');
  t.after(() => sql.close());
  sql.exec(readFileSync(new URL('schema.sql', import.meta.url), 'utf8'));
  const DB = {
    prepare: text => ({ bind: (...args) => ({ first: () => sql.prepare(text).get(...args), run: () => sql.prepare(text).run(...args) }) }),
    batch: statements => statements.forEach(s => s.run())
  };
  const time = Date.UTC(2026, 11, 25);
  t.mock.timers.enable({ apis: ['Date'], now: time });
  const send = async (id, group, extra) => (await worker.fetch(new Request('https://example.test/activity', {
    method: 'POST', headers: { 'content-type': 'application/json', 'content-length': '200' },
    body: JSON.stringify({ day: new Date().toISOString().slice(0, 10), installation: id.repeat(64),
      group: group?.repeat(64) ?? null, ...extra })
  }), { DB })).status;
  assert.equal(await send('a', 'b', { site: 'private' }), 400);
  assert.equal(await send('x', 'b'), 400);
  assert.equal(await send('a', 'b', { day: '2026-12-24' }), 400);
  assert.equal(await send('a'), 204);
  for (let i = 0; i < 3; i++) assert.equal(await send('a', 'b'), 204);
  await send('c', 'b');
  await send('d');
  const rows = () => sql.prepare('SELECT * FROM daily ORDER BY day').all().map(row => Object.values(row));
  const first = ['2026-12-25', 2, 3, 1, 1];
  assert.deepEqual(rows(), [first]);
  t.mock.timers.tick(86400000);
  assert.equal(await send('a', 'b'), 503);
  assert.deepEqual(rows(), [first]);
  for (let i = 0; i < 2; i++) await worker.scheduled({ scheduledTime: Date.now() }, { DB });
  assert.equal(await send('a', 'b'), 204);
  assert.deepEqual(rows(), [first, ['2026-12-26', 1, 1, 0, 0]]);
  assert.equal(sql.prepare('SELECT count(*) AS n FROM reports').get().n, 1);
});
