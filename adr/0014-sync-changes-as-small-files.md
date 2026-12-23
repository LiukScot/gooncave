# ADR 0014: Sync Sends Changes as Small Files

## Status

Accepted on 2026-12-23. Changes how often the sync file of
[ADR 0004](0004-flatpak-desktop-and-device-sync.md) is written. How a file is
written stays as in [ADR 0006](0006-sync-uploads-move-into-place.md) and
[ADR 0012](0012-google-drive-sync.md).

## Date

2026-12-23

## Context

1. Every change rewrote the whole sync file. On the owner's library that is
   1.03 million records and 31 MB, for changes that were almost always under
   50 KB before compression.
2. An upload filled the connection at 21 Mbit/s for about 12 seconds. In a test
   with an upload of that kind, a 600 KB picture usually took 216 ms instead of
   139 to 196 ms, and nearly 2 s at worst. The database and the thumbnails
   answered as fast as before, so the connection was the cause.
3. Every other open device then downloaded the 31 MB and compared all of it.
   Each start of the app did the same.

## Decision

- **One small file per upload.** `GoonCave/changes-<time>-<id>.json.gz` holds
  only the changed records, in the format of the sync file. Its name is new
  each time, so two devices never write the same file.
- **The sync file stays**, in format 1. It holds every record up to the last
  time a device folded the changes into it.
- **Folding.** A device folds the changes when they are 24 hours old, 200 files
  or 5 MB. A day matches the daily backup. 200 files are about 7 hours of
  constant changes, one every 2 minutes, and bound what a new device
  has to request. 5 MB is a sixth of the owner's sync file. A device waits for
  a network that does not cost per byte, and does not fold while the app
  closes.
- **A note after folding.** `folded-<time>-<id>.json.gz` names the version
  folded from, the new version and the files folded. A device that had merged
  all of them takes the new version as read without downloading it.
- **The state is in the database.** `sync_folder_state` says what this device
  read, and `sync_unsent` which records the folder still lacks. A record enters
  `sync_unsent` in the transaction that stamps it, so a crash or a failed
  upload loses nothing.
- **More than 50,000 changed records** travel as a new sync file, as when a
  device connects an empty folder.
- **Order.** Changes are sent first and folded after. Folded files are deleted
  only once the new sync file is in the folder, and only those the device had
  merged.

## Alternatives rejected

- **One file per kind of record** (the first idea of issue 781): 1.07 of 1.17
  million records are tags, and a new favorite brings tags. The most common
  change would still upload almost everything.
- **A speed limit for uploads:** at 1.2 MB/s the worst picture took 0.5 s
  instead of 2 s, but uploads lasted twice as long and the other devices still
  downloaded and compared everything.
- **A new sync file format:** older apps would have stopped syncing until
  updated.

## Consequences

- An older app keeps syncing through the sync file. It sees the changes of
  newer apps only once they are folded, up to a day later.
- When any device writes the sync file without a note, as an older app does,
  the others download it whole and compare it with their records. That also
  finds and sends again whatever the folder lost.
- A device that missed a change before it was folded downloads the sync file.
- The daily backup still uploads the whole library once a day from each device.
- Measured with a generated library of 1.09 million records in a local folder:
  one star uploads 169 bytes, and the other device downloads the same 169
  bytes. The sync file of that library is 4.3 MB; before, both would have moved
  it whole.
