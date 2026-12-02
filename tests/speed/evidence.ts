// Turns recorded profiles into the repowise-evidence-v1 documents that `repowise evidence add` reads.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import { SourceMap } from 'node:module';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { gunzipSync } from 'node:zlib';

export type Span = { file: string; symbol: string; start: number; end: number };
/** `null` is a line of this repository outside every indexed function. */
export type FindSpan = (file: string, line: number) => Span | null;
/** Where one frame of a stack is. `project` without a span is our code outside every indexed function. */
export type Frame = { kind: 'project'; span: Span | null } | { kind: 'dependency' } | { kind: 'other' };
/** A stack, innermost frame first, and how many samples had it. */
export type Stack = { frames: Frame[]; weight: number };

/**
 * The smallest indexed function around a line. The names in a build are not the names in the index
 * (minified, generic, closures), so positions are matched instead.
 */
export function spanFinder(spans: Span[]): FindSpan {
  const byFile = Map.groupBy(spans, ({ file }) => file);
  return (file, line) => (byFile.get(file) ?? [])
    .filter((span) => span.start <= line && line <= span.end)
    .reduce<Span | null>((best, span) => (best && best.end - best.start <= span.end - span.start ? best : span), null);
}

export function readSpans(index: string) {
  const database = new DatabaseSync(index, { readOnly: true });
  try {
    return database.prepare(
      'SELECT file_path AS file, symbol_id AS symbol, start_line AS start, end_line AS end FROM wiki_symbols'
      + " WHERE kind IN ('function', 'method')"
    ).all() as Span[];
  } finally {
    database.close();
  }
}

export function toEvidence(stacks: Stack[], tool: string, commit: string) {
  const self = new Map<Span, number>();
  const total = new Map<Span, number>();
  const add = (counts: Map<Span, number>, span: Span, weight: number) => counts.set(span, (counts.get(span) ?? 0) + weight);
  let [samples, explained, repoSelf, libraries] = [0, 0, 0, 0];
  for (const { frames, weight } of stacks) {
    samples += weight;
    const project = frames.findIndex(({ kind }) => kind === 'project');
    const first = frames[project];
    // Our code outside every indexed function keeps its own time: giving it to the caller would blame the wrong one.
    const owner = first?.kind === 'project' ? first.span : null;
    const inner = project < 0 ? frames : frames.slice(0, project);
    const dependency = inner.some(({ kind }) => kind === 'dependency');
    const seen = new Set(frames.flatMap((frame) => (frame.kind === 'project' && frame.span ? [frame.span] : [])));
    for (const span of seen) add(total, span, weight);
    if (seen.size > 0) explained += weight;
    if (owner) add(self, owner, weight);
    if (dependency) libraries += weight;
    else if (owner) repoSelf += weight;
  }
  const symbols = [...total].sort((a, b) => b[1] - a[1]).map(([span, all]) => {
    const own = self.get(span) ?? 0;
    return {
      path: span.file, function: span.symbol.slice(span.file.length + 2), line: span.start, exact: true,
      self: own, total: all, self_samples: own, total_samples: all
    };
  });
  return {
    format: 'repowise-evidence-v1', kind: 'profile', commit_sha: commit, dirty: false, tool: { name: tool },
    value_kind: 'cpu', unit: 'samples', total: samples, total_samples: samples,
    explained, repo_self: repoSelf, libraries, symbols
  };
}

type CpuProfile = {
  nodes: Array<{ id: number; children?: number[]; callFrame: { functionName: string; url: string; lineNumber: number; columnNumber: number } }>;
  samples: number[];
};

/** The stacks of a Chromium CPU profile, through the source maps in `assets`. */
export function browserStacks(profile: CpuProfile, assets: string, root: string, find: FindSpan): Stack[] {
  const maps = new Map<string, SourceMap | null>();
  const mapOf = (url: string) => {
    const file = path.join(assets, `${path.basename(new URL(url).pathname)}.map`);
    if (!maps.has(file)) maps.set(file, fs.existsSync(file) ? new SourceMap(JSON.parse(fs.readFileSync(file, 'utf8'))) : null);
    return maps.get(file);
  };
  const locate = ({ url, lineNumber, columnNumber }: CpuProfile['nodes'][number]['callFrame']): Frame => {
    if (!url.startsWith('http')) return { kind: 'other' };
    const entry = mapOf(url)?.findEntry(lineNumber, columnNumber);
    // Code the bundler added comes from no file.
    if (!entry || !('originalSource' in entry) || !entry.originalSource) return { kind: 'other' };
    const file = path.relative(root, path.resolve(assets, entry.originalSource));
    if (file.split(path.sep).includes('node_modules')) return { kind: 'dependency' };
    return { kind: 'project', span: find(file, entry.originalLine + 1) };
  };

  const nodes = new Map(profile.nodes.map((node) => [node.id, { name: node.callFrame.functionName, frame: locate(node.callFrame) }]));
  const parents = new Map(profile.nodes.flatMap(({ id, children = [] }) => children.map((child) => [child, id] as const)));
  const counts = new Map<number, number>();
  for (const id of profile.samples) counts.set(id, (counts.get(id) ?? 0) + 1);
  return [...counts].flatMap(([leaf, weight]) => {
    if (nodes.get(leaf)?.name === '(idle)') return [];
    const frames: Frame[] = [];
    for (let id: number | undefined = leaf; id !== undefined; id = parents.get(id)) {
      const node = nodes.get(id);
      if (node) frames.push(node.frame);
    }
    return [{ frames, weight }];
  });
}

export type SamplyProfile = {
  libs: Array<{ name: string }>;
  threads: Array<{
    processName: string;
    pid: number | string;
    samples: { stack: Array<number | null>; weight?: number[] | null; threadCPUDelta?: Array<number | null> | null };
    stackTable: { frame: number[]; prefix: Array<number | null> };
    frameTable: { func: number[]; address: number[] };
    funcTable: { resource: number[] };
    resourceTable: { lib: Array<number | null> };
  }>;
};

/** Where each address of the core is, inlined functions first. */
export type Locate = (addresses: number[]) => Map<number, Frame[]>;

export function readSamply(file: string) {
  return JSON.parse(gunzipSync(fs.readFileSync(file)).toString('utf8')) as SamplyProfile;
}

/**
 * The stacks of the process `name` in a samply profile. The FFmpeg processes it starts are left out:
 * the report counts them.
 */
export function coreStacks(profile: SamplyProfile, name: string, locate: Locate): Stack[] {
  const ours = new Set(profile.libs.flatMap((lib, index) => (lib.name === name ? [index] : [])));

  const processes = new Map<string, number>();
  const recorded = profile.threads.filter(({ processName }) => processName === name).map((thread) => {
    const { stack, weight, threadCPUDelta } = thread.samples;
    const counts = new Map<number | null, number>();
    let total = 0;
    stack.forEach((id, index) => {
      // samply also takes a sample when a thread stops running, which used no CPU.
      if (threadCPUDelta && !threadCPUDelta[index]) return;
      const samples = weight?.[index] ?? 1;
      counts.set(id, (counts.get(id) ?? 0) + samples);
      total += samples;
    });
    processes.set(String(thread.pid), (processes.get(String(thread.pid)) ?? 0) + total);
    return { thread, counts };
  });
  // A process the core starts has the core's name until it becomes FFmpeg.
  const [core] = [...processes].sort((a, b) => b[1] - a[1])[0] ?? [];
  if (core === undefined || ours.size === 0) throw new Error(`the recording has no samples of ${name}`);

  const stacks = recorded.filter(({ thread }) => String(thread.pid) === core).flatMap(({ thread, counts }) =>
    [...counts].map(([leaf, weight]) => {
      const addresses: Array<number | null> = [];
      for (let id = leaf; id !== null; id = thread.stackTable.prefix[id]) {
        const frame = thread.stackTable.frame[id];
        const lib = thread.resourceTable.lib[thread.funcTable.resource[thread.frameTable.func[frame]]];
        const address = thread.frameTable.address[frame];
        addresses.push(typeof lib === 'number' && ours.has(lib) && address >= 0 ? address : null);
      }
      return { addresses, weight };
    }));

  const located = locate([...new Set(stacks.flatMap(({ addresses }) => addresses.filter((address) => address !== null)))]);
  return stacks.map(({ addresses, weight }) => ({
    weight, frames: addresses.flatMap((address) => (address === null ? [] : located.get(address) ?? []))
  }));
}

/** Locates addresses with the debug information of `executable`, built from `root`. */
export const addressLocator = (executable: string, root: string, find: FindSpan): Locate => (addresses) => {
  // -a starts each answer with its address, and -i lists the inlined functions innermost first.
  const answer = execFileSync('addr2line', ['-e', executable, '-a', '-i'], {
    input: addresses.map((address) => `0x${address.toString(16)}`).join('\n'), encoding: 'utf8', maxBuffer: 1024 ** 3
  });
  const located = new Map<number, Frame[]>();
  let current: Frame[] = [];
  for (const line of answer.split('\n')) {
    if (line.startsWith('0x')) {
      current = [];
      located.set(Number(line), current);
      continue;
    }
    const match = /^(.+):(\d+)/.exec(line);
    if (!match) continue;
    const source = path.relative(root, path.normalize(match[1]));
    if (match[1].includes('/registry/src/')) current.push({ kind: 'dependency' });
    else if (match[1].startsWith(`${root}/`) && !source.startsWith('target/')) current.push({ kind: 'project', span: find(source, Number(match[2])) });
    else current.push({ kind: 'other' });
  }
  return located;
};
