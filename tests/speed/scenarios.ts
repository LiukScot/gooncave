import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { chromium, type CDPSession, type Page } from '@playwright/test';

import { releaseOnExit } from './cleanup.ts';
import { Core, until, type Build, type Usage } from './core.ts';
import { LIBRARY_FILES, seedLibrary } from './library.ts';

export type Measurement = Record<string, number | null>;
export type Run = Record<string, Measurement>;

const WORK_MS = 600_000;
const QUIET_MS = 1_500;
const LIST_PASSES = 25;
const PAGE_FILES = 100;
const SCROLL_PASSES = 2;
const SCROLL_STEPS = 40;
const DETAILS = 5;
const VIEWPORT = { width: 1280, height: 720 };

type Progress = { files: number; scanning: boolean };
type Scan = { status: string; error: string | null; startedAt: string; updatedAt: string };
type Listing = { files: Array<{ thumbUrl: string | null }> };

/** Ends when every file has its thumbnail and the core has stopped starting tools. Returns when the last thumbnail appeared. */
async function settled(core: Core) {
  let readyAt = 0;
  // Counted on disk: asking the core all along would show up in its own profile.
  await until('the thumbnails to be written', WORK_MS, async () => {
    core.check();
    // The first thumbnail makes the directory.
    return fs.existsSync(core.thumbnails) && fs.readdirSync(core.thumbnails).length >= LIBRARY_FILES;
  });
  await until('every file to have its thumbnail', WORK_MS, async () => {
    const { files, scanning } = await core.json<Progress>('/library/progress');
    if (files < LIBRARY_FILES || scanning) return false;
    const listing = await core.json<Listing>(`/files?limit=${LIBRARY_FILES}`);
    readyAt = Date.now();
    return listing.files.filter((file) => file.thumbUrl).length === LIBRARY_FILES;
  });
  let before = -1;
  let since = Date.now();
  // A quiet window: it watches for a tool that must not start.
  await until('the core to stop starting tools', WORK_MS, async () => {
    const { ffmpeg, ffprobe } = core.usage();
    if (ffmpeg + ffprobe !== before) {
      before = ffmpeg + ffprobe;
      since = Date.now();
    }
    return Date.now() - since >= QUIET_MS;
  });
  return readyAt;
}

function spent(before: Usage, after: Usage): Measurement {
  const difference = (a: number | null, b: number | null) => (a === null || b === null ? null : b - a);
  return {
    coreCpuMs: difference(before.coreCpuMs, after.coreCpuMs),
    toolCpuMs: difference(before.toolCpuMs, after.toolCpuMs),
    ffmpeg: after.ffmpeg - before.ffmpeg,
    ffprobe: after.ffprobe - before.ffprobe
  };
}

async function importLibrary(core: Core, startedAt: number): Promise<Measurement> {
  const readyAt = await settled(core);
  return { durationMs: readyAt - startedAt, ...spent({ coreCpuMs: 0, toolCpuMs: 0, ffmpeg: 0, ffprobe: 0 }, core.usage()) };
}

async function listFiles(core: Core): Promise<Measurement> {
  await settled(core);
  const before = core.usage();
  const start = Date.now();
  for (let pass = 0; pass < LIST_PASSES; pass += 1) {
    for (let offset = 0; offset < LIBRARY_FILES; offset += PAGE_FILES) {
      await core.json(`/files?limit=${PAGE_FILES}&offset=${offset}`);
    }
  }
  return { durationMs: Date.now() - start, ...spent(before, core.usage()) };
}

/** Waits until no duplicate scan runs. Returns the last one, or the idle state when there was none. */
async function scanEnded(core: Core) {
  let scan = await core.json<Scan>('/duplicates/scan/status');
  await until('the duplicate scan to end', WORK_MS, async () => {
    scan = await core.json<Scan>('/duplicates/scan/status');
    return scan.status !== 'running';
  });
  if (!['done', 'idle'].includes(scan.status)) throw new Error(`the duplicate scan ended as ${scan.status}: ${scan.error}`);
  return scan;
}

async function scanDuplicates(core: Core): Promise<Measurement> {
  await settled(core);
  const before = core.usage();
  const { status } = await core.json<{ status: string }>('/duplicates/scan/start', {
    method: 'POST', headers: { Origin: core.origin, 'Content-Type': 'application/json' }, body: '{}'
  });
  if (status === 'busy') throw new Error('a duplicate scan was already running');
  const { startedAt, updatedAt } = await scanEnded(core);
  // The scan's own times: the wait above notices its end up to 100 ms late, as long as a whole short scan.
  return { durationMs: Date.parse(updatedAt) - Date.parse(startedAt), ...spent(before, core.usage()) };
}

/** Records the time between frames until `stopFrames`. */
const startFrames = (page: Page) => page.evaluate(() => {
  const recorder = { frames: [] as number[], request: 0 };
  Object.assign(window, { scenarioRecorder: recorder });
  const next = (time: number) => {
    recorder.frames.push(time);
    recorder.request = requestAnimationFrame(next);
  };
  recorder.request = requestAnimationFrame(next);
});

const stopFrames = (page: Page) => page.evaluate(() => {
  const { frames, request } = (window as unknown as { scenarioRecorder: { frames: number[]; request: number } }).scenarioRecorder;
  cancelAnimationFrame(request);
  const gaps = frames.slice(1).map((time, index) => time - frames[index]);
  // Headless Chromium draws 60 frames a second.
  const missed = gaps.reduce((sum, gap) => sum + Math.max(0, Math.round(gap / (1000 / 60)) - 1), 0);
  return { droppedFrames: missed, longestFrameMs: Math.round(Math.max(0, ...gaps)) };
});

async function browserSeconds(cdp: CDPSession) {
  const { metrics } = await cdp.send('Performance.getMetrics');
  const ms = (name: string) => Math.round((metrics.find((metric) => metric.name === name)?.value ?? 0) * 1000);
  return { scriptMs: ms('ScriptDuration'), styleMs: ms('RecalcStyleDuration'), layoutMs: ms('LayoutDuration') };
}

async function browseGallery(core: Core, profile?: string): Promise<Measurement> {
  await settled(core);
  // Only the core under test answers: the internet's speed is not this code's.
  // Blocked by name, because Playwright's request routing turns off the HTTP cache the app uses.
  const browser = await chromium.launch({ args: ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1'] });
  try {
    const page = await (await browser.newContext({ viewport: VIEWPORT })).newPage();
    const appOrigin = core.origin;
    const deviceResponse = await page.request.get(appOrigin + '/device');
    if ('statistics' in (await deviceResponse.json()).user) {
      await page.request.put(appOrigin + '/activity', { headers: { Origin: appOrigin, 'Content-Type': 'application/json' }, data: 'false', failOnStatusCode: true });
    }
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(String(error)));
    let fileLists = 0;
    page.on('request', (request) => {
      if (new URL(request.url()).pathname === '/files') fileLists += 1;
    });
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Performance.enable');
    if (profile) {
      await cdp.send('Profiler.enable');
      await cdp.send('Profiler.setSamplingInterval', { interval: 200 });
      await cdp.send('Profiler.start');
    }
    const before = core.usage();
    const start = Date.now();
    await page.goto(`${core.origin}/app/gallery`);
    const cards = page.locator('[data-test-id="file-card"]');
    await cards.first().waitFor();
    const openedMs = Date.now() - start;

    await page.mouse.move(VIEWPORT.width / 2, VIEWPORT.height / 2);
    await startFrames(page);
    for (let pass = 0; pass < SCROLL_PASSES; pass += 1) {
      for (const direction of [1, -1]) {
        for (let step = 0; step < SCROLL_STEPS; step += 1) {
          await page.mouse.wheel(0, direction * 500);
          // Gesture timing: wheel steps spaced as a person scrolls.
          await page.waitForTimeout(40);
        }
      }
    }
    const frames = await stopFrames(page);

    const detail = page.locator('.file-detail-panel-current').first();
    for (let index = 0; index < DETAILS; index += 1) {
      await cards.nth(index).click({ position: { x: 8, y: 8 } });
      await detail.locator('.file-detail-media-wrap').first().waitFor();
      await page.keyboard.press('Escape');
      await detail.waitFor({ state: 'hidden' });
    }
    if (profile) {
      const recorded = await cdp.send('Profiler.stop');
      fs.writeFileSync(profile, JSON.stringify(recorded.profile));
    }
    const work = await browserSeconds(cdp);
    // The gallery starts a duplicate scan of its own: its cost counts only once it has ended.
    await scanEnded(core);
    await settled(core);
    if (errors.length > 0) throw new Error(`the gallery reported errors:\n${errors.join('\n')}`);
    return { openedMs, ...frames, ...work, fileLists, ...spent(before, core.usage()) };
  } finally {
    await browser.close();
  }
}

/**
 * Runs every scenario on a new library. Each one gets its own core, so no cost moves to another,
 * and starts from what the previous ones stored, as on a computer that is restarted.
 * With `profiles`, writes the recordings to that directory: the core's only when `recordCore` is set.
 */
export async function runScenarios(build: Build, profiles?: { directory: string; recordCore: boolean }): Promise<Run> {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gooncave-scenarios-'));
  const remove = () => fs.rmSync(directory, { recursive: true, force: true, maxRetries: 3 });
  const forget = releaseOnExit(remove);
  const run: Run = {};
  const scenario = async (name: string, measure: (core: Core, startedAt: number) => Promise<Measurement>, recordsCore = true) => {
    const profile = profiles?.recordCore && recordsCore ? path.join(profiles.directory, `${name}.core.json.gz`) : undefined;
    const startedAt = Date.now();
    const core = await Core.start(build, directory, profile);
    try {
      run[name] = await measure(core, startedAt);
    } catch (error) {
      // The log is deleted with the library.
      console.error(`${name} failed:`, error, `\nEnd of the core's log:\n${core.logTail()}`);
      throw error;
    } finally {
      await core.stop();
    }
    console.log(`${name}: ${JSON.stringify(run[name])}`);
  };
  try {
    execFileSync('sh', ['-c', seedLibrary(path.join(directory, 'library'))], { stdio: 'inherit' });
    await scenario('import', importLibrary);
    await scenario('file-list', listFiles);
    await scenario('duplicates-first', scanDuplicates);
    // Too short to record: most of its samples would be the core starting.
    await scenario('duplicates-again', scanDuplicates, false);
    // After the scans: opening the gallery starts one, which would otherwise read every file here.
    await scenario('gallery', (core) =>
      browseGallery(core, profiles && path.join(profiles.directory, 'gallery.cpuprofile')), false);
    return run;
  } finally {
    forget();
    remove();
  }
}
