import type { Run } from './scenarios.ts';

/** Counts that do not depend on the computer. Each one can fail a comparison, but only where it is stable. */
const COUNTS = ['ffmpeg', 'ffprobe', 'fileLists'];

const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
};
const range = (values: number[]) => {
  const [low, high] = [Math.min(...values), Math.max(...values)];
  return low === high ? `${low}` : `${low}–${high}`;
};

function valuesOf(runs: Run[], scenario: string, metric: string) {
  return runs.flatMap((run) => run[scenario]?.[metric] ?? []);
}

function rows(runs: Run[]) {
  const names = new Map<string, Set<string>>();
  for (const run of runs) {
    for (const [scenario, measured] of Object.entries(run)) {
      names.set(scenario, new Set([...names.get(scenario) ?? [], ...Object.keys(measured)]));
    }
  }
  return [...names].flatMap(([scenario, metrics]) => [...metrics].map((metric) => ({ scenario, metric })));
}

/** One build's numbers as a Markdown table. */
export function describe(runs: Run[]) {
  const lines = rows(runs).map(({ scenario, metric }) => {
    const values = valuesOf(runs, scenario, metric);
    return `| ${scenario} | ${metric} | ${values.length ? median(values) : 'not measured'} |`;
  });
  return ['| Scenario | Metric | Value |', '| --- | --- | ---: |', ...lines].join('\n');
}

/**
 * Compares the rounds of two builds. `problems` holds the counts that are higher in every round of the branch.
 * A count that differs between two rounds of the base is only reported: it would also fail without a change.
 */
export function compare(base: Run[], head: Run[]) {
  const problems: string[] = [];
  const lines = rows([...base, ...head]).map(({ scenario, metric }) => {
    const before = valuesOf(base, scenario, metric);
    const after = valuesOf(head, scenario, metric);
    const name = `| ${scenario} | ${metric} `;
    if (before.length === 0 || after.length === 0) {
      return `${name}| ${before.length ? range(before) : '–'} | ${after.length ? range(after) : '–'} | not compared |`;
    }
    const [from, to] = [median(before), median(after)];
    const change = to - from;
    let note = `${change > 0 ? '+' : ''}${change}${from ? ` (${change > 0 ? '+' : ''}${Math.round((100 * change) / from)}%)` : ''}`;
    if (COUNTS.includes(metric)) {
      const stable = before.length > 1 && new Set(before).size === 1;
      if (!stable) note += ', unstable on the base: reported only';
      else if (Math.min(...after) > from) {
        note = `❌ ${note}`;
        problems.push(`${scenario} ${metric}: ${from} on the base, ${range(after)} on this branch`);
      } else if (change > 0) note += ', not in every round: reported only';
    }
    return `${name}| ${from} (${range(before)}) | ${to} (${range(after)}) | ${note} |`;
  });
  return {
    problems,
    table: ['| Scenario | Metric | Base: median (range) | Branch: median (range) | Change |', '| --- | --- | ---: | ---: | --- |', ...lines].join('\n')
  };
}
