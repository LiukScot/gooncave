// Measures this checkout once, then records where its time goes: npm run speed:profile
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

import { addressLocator, browserStacks, coreStacks, readSamply, readSpans, spanFinder, toEvidence } from './evidence.ts';
import { describe } from './report.ts';
import { runScenarios } from './scenarios.ts';

const root = path.resolve(import.meta.dirname, '..', '..');
// Its own target directory: these flags would rebuild every dependency of the usual one.
const target = path.join(root, 'target', 'speed-profile');
const results = path.join(target, 'results');
const build = { core: path.join(target, 'release', 'gooncave-core'), frontend: path.join(target, 'dist') };

// What the builds depend on: evidence names the commit it measured.
const BUILT_FROM = ['core', 'frontend', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml'];

const git = (...args: string[]) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();

/** Why samply cannot record the core here, with what to do about it. */
function coreBlocker() {
  const setting = '/proc/sys/kernel/perf_event_paranoid';
  if (!fs.existsSync(setting)) return 'the core is recorded only on Linux';
  for (const [tool, argument, advice] of [
    ['samply', '--version', 'install it with: cargo install --locked samply'],
    ['addr2line', '--version', 'install binutils']
  ]) {
    if (spawnSync(tool, [argument]).error) return `${tool} is not installed: ${advice}`;
  }
  const level = fs.readFileSync(setting, 'utf8').trim();
  if (Number(level) > 1) {
    return `Linux does not let programs be recorded. Allow it with: echo 1 | sudo tee ${setting}\n`
      + `Restore it afterwards with: echo ${level} | sudo tee ${setting}`;
  }
  return null;
}

/** The Repowise index of this repository, or why its functions cannot be matched with this checkout. */
function findIndex() {
  const directory = path.join(path.dirname(git('rev-parse', '--path-format=absolute', '--git-common-dir')), '.repowise');
  const [index, state] = ['wiki.db', 'state.json'].map((name) => path.join(directory, name));
  if (!fs.existsSync(index) || !fs.existsSync(state)) return { problem: `there is no Repowise index in ${directory}` };
  const { last_sync_commit: commit } = JSON.parse(fs.readFileSync(state, 'utf8')) as { last_sync_commit?: unknown };
  if (typeof commit !== 'string' || !/^[0-9a-f]{40}$/.test(commit)) return { problem: `${state} does not name the indexed commit` };
  // The index knows functions by line, so one changed line would give time to the wrong function.
  const { status } = spawnSync('git', ['diff', '--quiet', commit, '--', ...BUILT_FROM], { cwd: root });
  if (status !== 0) return { problem: `the code differs from ${commit.slice(0, 9)}, the commit Repowise indexed: commit the changes and run repowise update` };
  return { index, commit };
}

const blocker = coreBlocker();
fs.rmSync(results, { recursive: true, force: true });
fs.mkdirSync(results, { recursive: true });
execFileSync('npm', ['--prefix', 'frontend', 'run', 'build', '--', '--sourcemap', '--outDir', build.frontend, '--emptyOutDir'],
  { cwd: root, stdio: 'inherit' });
execFileSync('cargo', ['build', '--release', '--locked', '-p', 'gooncave-core'], {
  cwd: root, stdio: 'inherit',
  env: {
    ...process.env, CARGO_TARGET_DIR: target, CARGO_PROFILE_RELEASE_DEBUG: '2', CARGO_PROFILE_RELEASE_STRIP: 'none',
    RUSTFLAGS: '-C force-frame-pointers=yes'
  }
});

console.log('\nMeasuring without recording, which slows the code down');
const measured = await runScenarios(build);
const report = `# Speed at ${git('describe', '--always', '--dirty', '--exclude=*')}\n\n${describe([measured])}\n`;
fs.writeFileSync(path.join(results, 'report.md'), report);

console.log('\nRecording');
try {
  await runScenarios(build, { directory: results, recordCore: blocker === null });
} catch (error) {
  if (blocker === null) {
    console.error('If samply says "mmap failed", this computer has too many CPUs for its memory limit. Use eight: taskset -c 0-7 npm run speed:profile');
  }
  throw error;
}
console.log(`\n${report}`);
console.log(`Recordings: ${results}\nOpen *.core.json.gz with \`samply load <file>\` and *.cpuprofile in the browser's developer tools.`);

const found = findIndex();
if (found.problem !== undefined) {
  console.log(`\nNothing was prepared for Repowise: ${found.problem}.`);
} else {
  const find = spanFinder(readSpans(found.index));
  const executable = fs.realpathSync(build.core);
  console.log('\nTo add them to the Performance section of Repowise, run in the indexed checkout:');
  for (const file of fs.readdirSync(results).sort()) {
    const [scenario, kind] = file.split('.');
    const recording = path.join(results, file);
    let evidence;
    if (kind === 'core') evidence = toEvidence(coreStacks(readSamply(recording), path.basename(executable), addressLocator(executable, root, find)), 'samply', found.commit);
    else if (kind === 'cpuprofile') {
      const profile = JSON.parse(fs.readFileSync(recording, 'utf8'));
      evidence = toEvidence(browserStacks(profile, path.join(build.frontend, 'assets'), root, find), 'v8-cpuprofile', found.commit);
    } else continue;
    const output = path.join(results, `${scenario}.${kind === 'core' ? 'core' : 'frontend'}.evidence.json`);
    fs.writeFileSync(output, `${JSON.stringify(evidence, null, 2)}\n`);
    console.log(`repowise evidence add '${output}' --workload '${scenario} ${kind === 'core' ? 'core' : 'frontend'}' --class load_test --commit ${found.commit}`);
  }
}
if (blocker !== null) {
  console.error(`\nThe core was not recorded: ${blocker}`);
  process.exitCode = 1;
}
