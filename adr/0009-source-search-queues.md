# ADR 0009: Source Searches Follow a Queue Instead of a 10-Second Timer

## Status

Accepted on 2026-12-13, for #608. [ADR 0016](0016-file-source-retries.md)
replaces the recurring 90-day searches and the global retry time.

## Context

1. Automatic source search ran one search every 10 seconds, the oldest file
   first. A search takes about a second, so a backlog of a few hundred files
   took hours, and a file added today waited behind all of them.
2. Fluffle and SauceNAO shared the one 10-second turn, so Fluffle, which has
   no published quota, ran at the pace chosen for SauceNAO.
3. The timer protected three things: Fluffle and SauceNAO from too many
   requests, the SauceNAO daily quota of the person's key, and the database
   from a search that holds `sources.writes` while the person uses the app.
4. A file whose week of daily searches found no source was never searched
   again, although both providers index new posts every day.
5. SauceNAO reports the searches left in its 30-second window and in its day
   (`short_remaining`, `long_remaining`) in every answer. The core read only
   the refusal that comes when they run out, and a restart forgot it.

## Decision

- **One round per second.** The worker runs a round of searches, then waits
  until a second has passed since the round started, and 10 seconds when no
  provider had a file to search. A round searches one file with each provider
  that is not paused. Searches stay one at a time: each holds `sources.writes`
  until the tags of its match are saved, so two parallel queues would wait on
  each other anyway.
- **SauceNAO follows its quota.** An answer with no searches left in the
  30-second window pauses SauceNAO for 30 seconds; none left in the day pauses
  it for an hour, as a refusal did before. The pause is saved in
  `user_settings` (`source_pauses`) and survives a restart. A count older than
  SauceNAO's day is ignored, so it cannot hold searches back for good. It stays on the
  device, because the quota belongs to the key, which does not sync.
- **Offline is not a search.** A provider that cannot be reached, or answers
  that it is offline, pauses for 30 seconds, and the search does not count. At
  one search a second, counting them would use up a night of the queue and
  stretch the intervals of files searched again with no search done.
- **New files first.** The queue of each provider holds files in their first
  week (newest first), then files searched again (longest waiting first).
  `schedule::queue` is the one place that computes when a provider searches
  a file next; the worker, the Sources window, the Settings counts and the
  iPhone background check all read it.
- **Searched again.** After its first week, a file without a source is
  searched again 1, 2 and 4 weeks after its last search, then every 90 days.
  Files whose week ended before this change are due at once, because their last
  search is older than a week. SauceNAO searches a file again only while more
  than 20 searches of its day are left, so files added in the evening still get
  theirs. Settings → File sources has "Search again files without a source",
  which saves the time of the click (`source_search_again`): every file last
  searched before it is due now, after the new files.
- **First frame first.** The first search of a video with a provider uses its
  first frame, which sites use for the post's preview. Later searches use a
  random frame between 10% and 90% of the video, as before.
- **iPhone.** `background::working` is true while the last round of searches
  found a file, so the long background window while charging stays open for
  them. It reads a flag the worker sets, not the queue: iOS asks every second.

## Alternatives rejected

- **A shorter fixed timer** (for example 2 seconds): still wastes time on
  Fluffle and still spends SauceNAO's quota without reading what is left.
- **Two parallel queues, one per provider**: both wait on `sources.writes`,
  which a search holds while it downloads the match's tags. Narrowing the lock
  to the database writes would let two searches of the same file interleave
  their saves, for a gain of about a second per SauceNAO search.
- **Searching files again every day forever**: spends SauceNAO's quota and
  Fluffle's capacity on files that rarely gain a source; the widening
  intervals find new posts within a month and then cost four searches a year.
