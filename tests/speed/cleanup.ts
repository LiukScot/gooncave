const pending = new Set<() => void>();

process.once('exit', () => {
  for (const release of [...pending].reverse()) {
    try {
      release();
    } catch (error) {
      console.error('Could not clean up:', error);
    }
  }
});
// Without a listener, a signal ends Node without its exit event.
for (const signal of ['SIGINT', 'SIGTERM'] as const) process.once(signal, () => process.exit(1));

/** Runs `release` when the process ends, even when it is interrupted, unless the returned function is called first. */
export function releaseOnExit(release: () => void) {
  pending.add(release);
  return () => {
    pending.delete(release);
  };
}
