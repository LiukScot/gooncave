const code = /^[a-f0-9]{64}$/;
const utcDay = time => new Date(time).toISOString().slice(0, 10);

export default {
  async fetch(request, { DB }) {
    if (request.method !== 'POST' || new URL(request.url).pathname !== '/activity') {
      return new Response(null, { status: 404 });
    }
    const size = Number(request.headers.get('content-length'));
    if (!(size > 0 && size <= 256) || request.headers.get('content-type') !== 'application/json') {
      return new Response(null, { status: 400 });
    }
    const data = await request.json().catch(() => null);
    const valid = value => typeof value === 'string' && code.test(value);
    if (!data || Object.keys(data).length !== 3 || data.day !== utcDay(Date.now()) ||
        !valid(data.installation) || !(data.group === null || valid(data.group))) {
      return new Response(null, { status: 400 });
    }
    if (await DB.prepare('SELECT 1 FROM reports WHERE day < ? LIMIT 1').bind(data.day).first()) {
      return new Response(null, { status: 503 });
    }
    await DB.prepare(`INSERT INTO reports(day,installation,participant) VALUES(?,?,?)
      ON CONFLICT(day,installation) DO UPDATE SET participant=excluded.participant
      WHERE participant IS NOT excluded.participant`).bind(data.day, data.installation, data.group).run();
    return new Response(null, { status: 204 });
  },

  async scheduled({ scheduledTime }, { DB }) {
    const today = utcDay(scheduledTime);
    await DB.batch([
      DB.prepare('INSERT OR IGNORE INTO totals SELECT * FROM daily WHERE day < ?').bind(today),
      DB.prepare('DELETE FROM reports WHERE day < ?').bind(today)
    ]);
  }
};
