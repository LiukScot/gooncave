// An Electron app with only the browser engine, for browser.spec.ts.
const { app } = require('electron');
const { Engine } = require('./browser');

globalThis.engine = null;
app.whenReady().then(() => {
  globalThis.engine = new Engine(
    {
      fetch: 'const response = await fetch(url); return {status: response.status, body: await response.text()};',
      challenged: 'return false;'
    },
    () => null
  );
});
// The engine's hidden windows are the only ones; the app stays until the test closes it.
app.on('window-all-closed', () => {});
