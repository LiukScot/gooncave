// Measures this checkout against another commit on the same computer: npm run speed:compare -- <commit>
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

import { releaseOnExit } from './cleanup.ts';
import type { Build } from './core.ts';
import { compare } from './report.ts';
import { runScenarios, type Run } from './scenarios.ts';

// Two are enough to see whether a count is stable. Each round takes a few minutes for each build.
const ROUNDS = 2;

const root = path.resolve(import.meta.dirname, '..', '..');
const results = path.join(root, 'test-results');
// In target/ because it is ignored by Git and on disk: /tmp is often memory.
const work = path.join(root, 'target', 'speed-compare');
const baseCheckout = path.join(work, 'checkout');

function run(command: string, args: string[], cwd = root, env: NodeJS.ProcessEnv = {}) {
  execFileSync(command, args, { cwd, stdio: 'inherit', env: { ...process.env, ...env } });
}

/**
 * Builds a checkout and copies the result, so another build cannot replace it during the rounds.
 * Two checkouts must never share `target`: Cargo compares file times, so it would take the older
 * files of one checkout for already built and leave the other's core in place.
 */
function build(checkout: string, name: string, target: string): Build {
  const built = { core: path.join(work, name, 'gooncave-core'), frontend: path.join(work, name, 'dist') };
  run('npm', ['--prefix', 'frontend', 'run', 'build'], checkout);
  run('cargo', ['build', '--locked', '-p', 'gooncave-core'], checkout, { CARGO_TARGET_DIR: target });
  fs.mkdirSync(path.dirname(built.core), { recursive: true });
  fs.copyFileSync(path.join(target, 'debug', 'gooncave-core'), built.core);
  fs.cpSync(path.join(checkout, 'frontend', 'dist'), built.frontend, { recursive: true });
  return built;
}

const [reference] = process.argv.slice(2);
if (!reference) {
  console.error('Name the commit to compare with: npm run speed:compare -- origin/main');
  process.exit(2);
}
const commit = execFileSync('git', ['rev-parse', '--verify', '--end-of-options', `${reference}^{commit}`], { cwd: root, encoding: 'utf8' }).trim();

releaseOnExit(() => {
  try {
    if (fs.existsSync(baseCheckout)) run('git', ['worktree', 'remove', '--force', baseCheckout]);
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
});
fs.rmSync(work, { recursive: true, force: true });
// --force: Git may still list this worktree when a killed run left it behind.
run('git', ['worktree', 'add', '--force', '--detach', baseCheckout, commit]);
run('npm', ['ci', '--prefix', 'frontend'], baseCheckout);
// Kept between runs for its dependencies. The base is always rebuilt, because its checkout is always newer.
const base = build(baseCheckout, 'base', path.join(root, 'target', 'speed-base'));
const head = build(root, 'head', path.join(root, 'target'));

const runs: Record<'base' | 'head', Run[]> = { base: [], head: [] };
let baseFailure: unknown;
for (let round = 1; round <= ROUNDS; round += 1) {
  // Alternated, so a computer that slows down slows both builds.
  for (const [name, measured] of [['base', base], ['head', head]] as const) {
    if (name === 'base' && baseFailure) continue;
    console.log(`\nRound ${round} of ${ROUNDS}: ${name}`);
    try {
      runs[name].push(await runScenarios(measured));
    } catch (error) {
      // A base that has completed a round can run the scenarios: ignoring this failure would hide a regression.
      if (name === 'head' || runs.base.length > 0) throw error;
      // The scenarios follow this branch, so the base may lack what they look for. This branch is still checked.
      baseFailure = error;
    }
  }
}

const { problems, table } = compare(runs.base, runs.head);
const summary = [
  `## Speed compared with ${commit.slice(0, 9)}`,
  baseFailure ? `⚠️ Nothing was compared: the base cannot run these scenarios (${String(baseFailure).split('\n')[0]}).` : '',
  table,
  problems.length > 0
    ? `❌ These counts grew in every round:\n\n${problems.map((problem) => `- ${problem}`).join('\n')}`
    : !baseFailure && 'No stable count grew. Times, CPU and frames are only reported.'
].filter(Boolean).join('\n\n');
fs.mkdirSync(results, { recursive: true });
fs.writeFileSync(path.join(results, 'speed-comparison.json'), `${JSON.stringify({ commit, rounds: ROUNDS, ...runs }, null, 2)}\n`);
console.log(`\n${summary}`);
if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
if (problems.length > 0) process.exitCode = 1;
