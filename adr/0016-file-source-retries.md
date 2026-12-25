# ADR 0016: Stop automatic source searches after four retries

## Status

Accepted for #608. Amends [ADR 0009](0009-source-search-queues.md).

## Context

Selecting a target both enabled uploads of previews and decided when a file
had a source. Clearing the selection to accept any match disabled searches.
Every unmatched file generated requests every 90 days indefinitely. The
global retry time also advanced searches that still had attempts scheduled.

## Decision

Count finished local attempts only. Replacing the content at a path resets its
provider history and pending requests. Search again prepares the list on the
background connection and queues unchanged files in one write transaction.

Store the switch separately. Keep the existing site keys and infer the old
switch position until the person saves a choice. Starting with Any site on
an existing installation must never enable uploads on its own.

Keep the first week, the two provider queues, their order and the SauceNAO
reserve. Each provider retries after successive waits of 7, 14, 28 and 90
days. A match with tags from any preferred site stops both queues. With no
preference, any enabled booru qualifies. Visibility does not affect matching.

Migration 0052 adds a local retry request per file and provider. Migration
0053 installs the replacement trigger separately so both preview versions
of 0052 can upgrade without editing the migration log. Search again
records just the stopped files and available providers in one SQL statement.
A counted attempt consumes the request. Offline and quota errors preserve it.
The 64-row history retains each provider’s first counted attempt, the four
most recent counted attempts and its latest successful result. Otherwise a
burst of errors on one provider can reset the other provider’s schedule.

Newly synced results are marked as imported so they do not consume local
attempts. Earlier records lack provenance and keep their old meaning. An
older binary can ignore the new table and column but resumes its old search
policy. Keep both devices updated.

Preferred sites determine when searches stop. A separate visibility filter
could hide a valid result even after the search stopped. Show qualifying matches
from all sites and ignore saved visibility choices. Leave per-site counts out
of settings to avoid aggregating library tags just to choose a site.

## Alternatives and costs

- Requiring preferred sites would keep the old setup cost for people who
  accept any match.
- Repeating the final interval forever would find late posts at the cost of
  continued uploads. Those posts now require a manual search.
- A single retry timestamp costs less storage but cannot identify which
  files had already stopped when the person pressed Search again.
