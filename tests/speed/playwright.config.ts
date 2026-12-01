import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { defineConfig } from '@playwright/test';

import { quote, seedLibrary } from './library.ts';

const port = Number(process.env.SPEED_PORT || 4174);
const root = path.resolve(__dirname, '..', '..');
// This file loads in the main process and again in each worker: only the process that creates the directory removes it.
const ownsDirectory = process.env.SPEED_DIRECTORY === undefined;
process.env.SPEED_DIRECTORY ??= fs.mkdtempSync(path.join(os.tmpdir(), 'gooncave-speed-'));
const directory = process.env.SPEED_DIRECTORY;
// /tmp is often memory, and this library is too large to leave there after every run.
if (ownsDirectory) process.on('exit', () => fs.rmSync(directory, { recursive: true, force: true, maxRetries: 3 }));
const coreLog = process.env.SPEED_CORE_LOG ??= path.join(directory, 'core.log');
const library = path.join(directory, 'library');

export default defineConfig({
  testDir: '.',
  testMatch: 'speed.spec.ts',
  outputDir: path.join(root, 'test-results'),
  timeout: 120_000,
  fullyParallel: false,
  workers: 1,
  reporter: 'list',
  use: { baseURL: `http://127.0.0.1:${port}`, headless: true },
  projects: [
    { name: 'desktop', use: { viewport: { width: 1280, height: 720 } } },
    {
      name: 'iphone',
      use: {
        hasTouch: true,
        isMobile: true,
        viewport: { width: 375, height: 812 },
        launchOptions: {
          args: ['--blink-settings=primaryHoverType=1,availableHoverTypes=1,primaryPointerType=2,availablePointerTypes=2']
        }
      }
    }
  ],
  webServer: {
    command: `${seedLibrary(library)} && npm --prefix frontend run build && cargo run --locked -p gooncave-core -- ${quote(path.join(directory, 'data'))} ${quote(library)} ${quote(path.join(root, 'frontend', 'dist'))} ${port} 2>&1 | tee ${quote(coreLog)}`,
    cwd: root,
    port,
    reuseExistingServer: false,
    timeout: 600_000
  }
});
