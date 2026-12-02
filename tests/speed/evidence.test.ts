import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

import { browserStacks, coreStacks, spanFinder, toEvidence, type Frame, type SamplyProfile, type Span } from './evidence.ts';

const span = (symbol: string, start: number, end: number): Span => ({ file: 'a.ts', symbol: `a.ts::${symbol}`, start, end });
const [outer, inner] = [span('outer', 1, 20), span('inner', 5, 8)];
const project = (value: Span | null): Frame => ({ kind: 'project', span: value });

test('a line belongs to the smallest function around it', () => {
  const find = spanFinder([outer, inner]);
  assert.equal(find('a.ts', 6), inner);
  assert.equal(find('a.ts', 12), outer);
  assert.equal(find('a.ts', 30), null);
  assert.equal(find('b.ts', 6), null);
});

test('time goes to the innermost function of the project, and to each function on the stack once', () => {
  const evidence = toEvidence([
    { frames: [project(inner), project(outer), project(outer)], weight: 3 },
    { frames: [{ kind: 'dependency' }, project(outer)], weight: 2 },
    { frames: [{ kind: 'other' }], weight: 5 }
  ], 'tool', 'abc');
  assert.deepEqual(evidence.symbols.map(({ function: name, self, total }) => [name, self, total]), [['outer', 2, 5], ['inner', 3, 3]]);
  assert.deepEqual([evidence.total, evidence.explained, evidence.repo_self, evidence.libraries], [10, 5, 3, 2]);
});

test('code outside every function does not give its time to the caller', () => {
  const { symbols } = toEvidence([{ frames: [project(null), project(outer)], weight: 4 }], 'tool', 'abc');
  assert.deepEqual(symbols.map(({ function: name, self, total }) => [name, self, total]), [['outer', 0, 4]]);
});

test('a browser position is read through the source map, without the idle time', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gooncave-evidence-'));
  try {
    const assets = path.join(root, 'dist');
    fs.mkdirSync(assets);
    // Column 0 of the built file comes from no file, and column 1 is line 6 of a.ts.
    fs.writeFileSync(path.join(assets, 'app.js.map'), JSON.stringify({ version: 3, sources: ['../a.ts'], names: [], mappings: 'A,CAKA' }));
    const frame = (functionName: string, url: string, columnNumber = 0) => ({ functionName, url, lineNumber: 0, columnNumber });
    const stacks = browserStacks({
      nodes: [
        { id: 1, children: [2, 3, 4], callFrame: frame('(root)', '') },
        { id: 2, callFrame: frame('(idle)', '') },
        { id: 3, callFrame: frame('x', 'http://127.0.0.1/assets/app.js', 1) },
        { id: 4, callFrame: frame('y', 'http://127.0.0.1/assets/app.js') }
      ],
      samples: [2, 3, 3, 4]
    }, assets, root, spanFinder([outer, inner]));
    assert.deepEqual(stacks, [
      { frames: [project(inner), { kind: 'other' }], weight: 2 },
      { frames: [{ kind: 'other' }, { kind: 'other' }], weight: 1 }
    ]);
  } finally {
    fs.rmSync(root, { recursive: true });
  }
});

test('a core recording keeps the CPU samples of the core, not those of the processes it starts', () => {
  const thread = (processName: string, pid: number, stack: number[], threadCPUDelta: number[]): SamplyProfile['threads'][number] => ({
    processName, pid, samples: { stack, threadCPUDelta },
    // Stack 2 is a libc function, called from stack 1, called from stack 0. Both callers are in the core.
    stackTable: { frame: [0, 1, 2], prefix: [null, 0, 1] },
    frameTable: { func: [0, 0, 1], address: [100, 300, 200] },
    funcTable: { resource: [0, 1] },
    resourceTable: { lib: [0, 1] }
  });
  const stacks = coreStacks({
    libs: [{ name: 'core' }, { name: 'libc' }],
    threads: [
      thread('core', 10, [2, 2, 2, 0], [5, 5, 0, 5]),
      // A child of the core, before and after it becomes FFmpeg.
      thread('core', 11, [0], [5]),
      thread('ffmpeg', 12, [0, 0, 0, 0, 0], [5, 5, 5, 5, 5])
    ]
  }, 'core', (addresses) => {
    assert.deepEqual(addresses, [300, 100]);
    return new Map([[100, [project(outer)]], [300, [project(inner)]]]);
  });
  assert.deepEqual(stacks, [
    { weight: 2, frames: [project(inner), project(outer)] },
    { weight: 1, frames: [project(outer)] }
  ]);
});
