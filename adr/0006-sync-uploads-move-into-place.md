# ADR 0006: Sync Uploads Are Moved into Place

## Status

Accepted on 2026-11-29. Replaces the direct PUT over the sync file and the
daily backups.

## Date

2026-11-29

## Context

1. Each sync wrote the whole sync file (31 MB on the owner's library) with one
   PUT over the old one, guarded by `If-Match`.
2. Twice, on 2026-11-28 and 2026-11-29, the owner's Nextcloud 34.0.5 logged an
   interrupted upload and kept a file version of exactly the bytes it had
   received: 16,302,080 of 31,235,139 and 26,894,336 of 31,244,860. An iPhone
   read the first one as a damaged sync file.
3. Nextcloud uses a `.part` file only when it says it can create one. For a
   path that does not exist yet it says no, so it writes straight over an
   existing file. A new file does get a `.part` file.
4. Reproduced on an isolated Nextcloud 34.0.5 with an 8 MiB PUT cut after
   4 MiB: over an existing file, 4 MiB stayed on disk while HEAD still gave
   the full size. To a new name, nothing stayed.

## Decision

- **Upload, then move.** A write goes to a new name in `GoonCave/`, then MOVE
  puts it over the target. This covers the sync file and the daily backups.
- **ETag check on the target.** `If-Match` on a MOVE names the moved file, so
  the request uses `If: <target> (["etag"])`. A HEAD just before it covers
  servers that ignore `If`. If a server refuses the MOVE while HEAD still
  gives the expected ETag, the MOVE is repeated without `If`. A first write
  uses `Overwrite: F`.
- **ETag after the move.** It is kept only if HEAD then gives the ETag of the
  uploaded file. Otherwise the next sync reads the whole file, so another
  device's write in between is not missed.
- **No usable MOVE.** On 405, 501 or 502 the file is written in place, as
  before.
- **Clean-up.** Nextcloud is told to skip its trash for the replaced file and
  for discarded uploads. The daily backup deletes unfinished uploads more than
  a day old; a newer one may be another device's upload.

## Consequences

- On Nextcloud, MOVE deletes the old file and then moves the new one. If the
  server stops in between, the sync file is missing, not damaged, and the next
  sync creates it again. The file's version history on Nextcloud is not kept;
  the 14 daily backups are.
- Each write needs a few more small requests. A server without a usable MOVE
  receives the file twice and can still keep half of it.
- On a server that refuses or ignores ETags in `If`, another device's write
  can be lost if it lands between the HEAD and the MOVE.
- The file format is the same. A device with an older version still writes in
  place until it is updated.
- Checked on the isolated Nextcloud with the app's own code: an upload cut
  after 4 MiB left the sync file whole with the same ETag and no leftover, the
  next upload worked, an old ETag was refused, and the trash did not grow.
  Other WebDAV servers were not tested.

## Rejected alternatives

- **Smaller uploads:** change the sync format on every device and do not
  protect the file by themselves.
- **Only repairing the damaged file:** the rebuild already exists, but until
  the other devices sync again it lacks the changes they made after the last
  backup.
- **Nextcloud's chunked upload:** works only on Nextcloud.

## Before changing this

Writing over the sync file directly brings back damaged files on Nextcloud.
Moving without the ETag check lets one device overwrite another's changes.
