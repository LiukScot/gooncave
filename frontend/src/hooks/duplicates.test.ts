import { describe, expect, it } from 'vitest';

import { policyStatusInterval } from './duplicates';

describe('policyStatusInterval', () => {
  it('asks often while a run is queued or running', () => {
    expect(policyStatusInterval({ queued: true, latestRun: null }, false)).toBe(800);
    expect(policyStatusInterval({ queued: false, latestRun: { status: 'running' } }, false)).toBe(800);
  });

  it('asks slowly while the page watches, and never otherwise', () => {
    expect(policyStatusInterval({ queued: false, latestRun: { status: 'completed' } }, true)).toBe(30_000);
    expect(policyStatusInterval({ queued: false, latestRun: { status: 'completed' } }, false)).toBe(false);
    expect(policyStatusInterval(undefined, false)).toBe(false);
  });
});
