import http from 'node:http';
import { createRequire } from 'node:module';
import type { AddressInfo } from 'node:net';
import path from 'node:path';

import { _electron as electron, expect, test, type ElectronApplication } from '@playwright/test';

// Outside Electron, `require('electron')` returns the binary's path.
const ELECTRON_BINARY: unknown = createRequire(__filename)('electron');
if (typeof ELECTRON_BINARY !== 'string') throw new Error('The electron package did not return the path of its binary.');

let app: ElectronApplication;
let server: http.Server;
let origin: string;

test.beforeEach(async () => {
  server = http.createServer((request, response) => {
    // `/hang` is a site that stopped answering: the request stays open.
    if (request.url === '/hang') return;
    response.end(request.url === '/robots.txt' ? 'User-agent: *' : 'page');
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  app = await electron.launch({ executablePath: ELECTRON_BINARY, args: [path.join(__dirname, 'browser.fixture.js')] });
  await expect.poll(() => app.evaluate(() => (globalThis as { engine?: unknown }).engine !== null)).toBe(true);
});

test.afterEach(async () => {
  await app?.close();
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
});

test('a page that never answers fails and lets the next request through', async () => {
  const results = await app.evaluate(async (_electron, origin) => {
    type Engine = { requestMs: number; fetch: (request: object) => Promise<{ body: string }> };
    const engine = (globalThis as unknown as { engine: Engine }).engine;
    engine.requestMs = 1_000;
    const request = (url: string) => ({ url, origin, domain: '127.0.0.1', cookies: [], check: {} });
    const hung = engine.fetch(request(`${origin}/hang`)).then(
      () => 'answered',
      (error: Error) => error.message
    );
    const next = engine.fetch(request(`${origin}/next`)).then((page) => page.body);
    return Promise.all([hung, next]);
  }, origin);

  expect(results).toEqual(['unreachable', 'page']);
});
