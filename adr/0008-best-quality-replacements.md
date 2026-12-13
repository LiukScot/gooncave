# ADR 0008: A Better Copy Replaces a Library File in Place

## Status

Accepted on 2026-12-07, for #678.

## Date

2026-12-07, amended 2026-12-11 for #770 (videos and GIFs)

## Context

1. A library picture is often a worse copy of a post on a site: an upload
   shrunk or recompressed by another app, or a rule34 copy of an e621 post
   at a lower resolution.
2. The library keys a file's tags, removed tags, found sources, relations
   and stars by `files.id`, read marks by `files.id`, favorites by
   `files.path`, and WD14 results, kept files and the trash by SHA-256. A new
   file has a new id, path and hash, so none of them follow it by themselves.
3. Sync records are keyed by SHA-256. A device that has not synced yet keeps
   giving tags and stars to the old file, and those records reach the others
   after they replaced it.
4. A deletion record of the old file, applied after the move, deletes
   whatever is still keyed by the old file on the device that applies it.

## Decision

- **Replace in place.** A worker compares each local still picture with the
  posts it came from: its favorites and the posts whose tags it has (they were
  checked as the same picture when their tags were copied). It downloads a
  post only when the site says its file has more pixels, or as many pixels
  as a lossless file or a larger file, and replaces the picture only when the
  downloaded file is better and looks the same. The better file is always
  downloaded, under a free name (`favorite-<site>-<post>-2.<ext>`, …) when the
  library already has a file at the post's place, which is often the file
  being replaced (`favorite_library::fetch_replacement`).
- **Move the data, then trash the old file.** The rows keyed by the old file
  move to the new one in one transaction (`best_quality::move_file_data`),
  tags with the canonical form search matches them by.
  Of two stars or two read marks, the later one stays. The old file goes to
  the trash, so the original can be restored for 14 days; with the trash off
  it is deleted at once, like any deleted file.
- **Sync the replacement as its own record.** `file_replacements` holds the
  old hash, the new hash and the time. It syncs as the `replaced` kind, keyed
  by the old file.
- **Move late data after each pass of applied records.** After applying
  records, each device moves to the new file what still reaches a replaced
  file in the trash (`best_quality::realign`). It runs outside the pass, so
  the moves count as local changes and upload. Applying a record never
  redirects it to the new file, so a deletion record of the old file cannot
  delete the new file's data.
- **A post that is not a favorite needs a way to reach other devices.** It
  replaces a file only while originals upload to the sync folder or no folder
  is connected.
- **The worker is off by default** and is turned on in Settings → Extra:
  it downloads posts and moves library files to the trash on its own.
  `quality_checks` remembers each post compared with a file and what the post
  said about its file, so a post is downloaded again only when its site
  changed the file.
- **The favorites sync decides which favorites to compare.** It reads every
  saved post anyway, so it compares the post's announced size with the library
  file at no cost and queues only the better ones. Asking the site for each
  favorite again would cost one request per favorite and would not notice a
  replaced file later. A downloaded favorite is recorded as compared with its
  own post when it is saved, and a post that gives no size is recorded so, so
  neither costs the worker a request.
- **Favorites compared before the fix of PR #769 are compared again.** Until
  then a favorite GoonCave saved itself was compared with its own file and
  recorded as not better. Migration `0048_quality_checks_recheck_favorites.sql`
  deletes every favorite's `not-better` row, so each is compared once more: by
  the favorites sync where it decides, at one request otherwise.

### Videos and GIFs (#770)

- **Same format only.** MP4 replaces MP4, WebM replaces WebM, GIF replaces
  GIF. A change of codec or container is never a replacement. A file known
  only from sync has no extension; the device that holds it decides.
- **Same clip, checked after the download.** The lengths are within 2%
  (`duplicates::close_durations`), the frames at a quarter, half and three
  quarters, taken at the same seconds in both, are the same pictures
  (`duplicates::same_clip`, the duplicate scan's check), and the sound
  matches: both have a sound track or neither, and the loudness of 2 s around
  each moment (mono, 8 kHz, 50 ms blocks) differs by at most 2 dB on average.
  Re-encodes at AAC 64 and 192 kbit/s and Opus differed by at most 1.3 dB in
  tests, another sound by 3.3 dB or more. A silent copy never replaces one with
  sound; one with sound may replace a silent one.
- **No size limit, but room on the disk.** A copy is downloaded only when the
  disk keeps 1 GiB free after it. Every favorite download is bounded by the
  size its site gives plus 10%, not by a fixed 500 MiB.
- **Wi-Fi on iPhone.** Videos and GIFs download only on a network that is
  not expensive (cellular, a phone's hotspot) or constrained (Low Data Mode).

## Consequences

- One sync record per replaced file. Older versions keep the new records
  without applying them; until updated, they keep data that reaches the old
  file on the old file in the trash.
- A file restored from the trash does not get back what moved to the new
  file.
- A favorite on a site with daily sync costs no request until its post says it
  is better; then it costs one request and a download. Any other compared post
  costs one request, and a post found by tagging costs one more every 90 days.
- Posts whose site gives no size are never replaced.
- A video or a GIF costs a full download before its frames and sound can be
  compared; on iPhone that waits for Wi-Fi, and a copy cut short by the end of
  a background window starts again at the next round.

## Rejected alternatives

- **Overwrite the original on disk and keep the file row.** The hash changes
  anyway, every other device would see a deletion and a new file, and the old
  file could not be restored.
- **Redirect records of the old file when they are applied.** A deletion
  record of the old file would then delete the new file's tags and stars.
- **A size limit for videos.** Clips on these sites often run to gigabytes;
  a limit would leave exactly the files worth improving. The disk margin and
  the announced size protect the disk instead.
- **A single frame of a GIF.** Two GIFs with the same first frame can go on
  differently; three frames over the clip tell them apart.
- **Sound as a quality criterion.** A higher audio bitrate says little about
  the clip and would let a re-dubbed copy with a richer track win; sound only
  decides whether two copies are the same clip.
- **Merge through the duplicate policy.** It keeps one of the copies already
  in the library and does not download; it would also delete a copy without
  moving its tags.
