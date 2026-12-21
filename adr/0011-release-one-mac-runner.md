# ADR 0011: The Release Builds the IPA Without Testing the Shell Again

## Status

Accepted on 2026-12-21.

## Context

1. The release asked for two macOS runners at once: one built the IPA, the
   other ran the iPhone shell tests.
2. On 2026-12-21 GitHub had no macOS arm64 runner free. The test job was
   cancelled after 15 minutes ("The job was not acquired by Runner of type
   hosted even after multiple attempts"), the draft was skipped, and the
   release had to be started again by hand. The IPA job also waited 10 minutes.
3. Pull requests ran the shell tests, but `main` did not require them.

## Decision

- The release calls `ios.yml` with `skip-tests: true`, so it needs one macOS
  runner.
- `iPhone app / Test the iPhone shell` is a required check on `main`. A pull
  request whose changes the tests do not read reports it as skipped, which
  passes.

## Alternatives rejected

- **Test after the build, in the same job.** One runner, but about 4 more
  minutes for every release and pull request IPA.
- **Keep both jobs.** Every macOS shortage stops the release until someone
  re-runs it.

## Consequences

- A release needs one macOS runner and takes about 8–10 minutes.
- `main` does not require pull requests to be up to date, so two pull
  requests tested apart can merge untested together. This was already true of
  every other check.
