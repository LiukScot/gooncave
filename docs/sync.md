# Sync between devices

Every GoonCave app can keep its library in step with the owner's other
devices through a shared folder. Sync needs no GoonCave server. The decision is
recorded in [ADR 0004](../adr/0004-flatpak-desktop-and-device-sync.md).

## Where the data goes

- The owner connects either Google Drive or a WebDAV folder. A device uses one
  at a time: connecting one disconnects the other, and only once the new one
  answered. A cancelled or failed Google sign-in leaves the old folder
  connected ([ADR 0012](../adr/0012-google-drive-sync.md)).
- Files that are only in the old folder leave the Gallery with another folder.
  GoonCave says how many before it connects one. A booru favorite counts once
  its post was deleted from the site. Files in the trash are not counted; those
  whose original is only in the old folder can no longer be restored.
- The owner chooses the folder in the app. Each device connects to the same
  folder.
- Another address or another user name counts as another folder. The device
  first takes what that folder holds, then adds its own records. Records that
  say what the device already has are marked as applied in one comparison; only
  the others are applied one by one.

### Google Drive

- GoonCave makes a `GoonCave` folder in My Drive, or finds the one another
  device of the same account made. It may be renamed or moved: its id and a
  mark on it find it, not its name.
- GoonCave asks Google only for the files it made itself (`drive.file`). It
  cannot see the rest of the Drive.
- The sign-in stays in this device's database. Sync and backups never carry it.
  Disconnect deletes it here and leaves the folder in Drive.
- Drive cannot refuse a write that would replace another device's. Each upload
  is a new file, and then deletes only the versions it had read. Two uploads at
  the same moment leave two sync files; the next device merges both and writes
  one.
- When the folder is deleted or in Drive's trash, sync stops and says so. It
  does not take it for an empty folder.
- Files GoonCave deletes skip Drive's trash: GoonCave has its own.

## When the app syncs

- On every start, the app reads the remote copy and merges new data into its
  own database.
- While the app is open it asks the folder every 2 minutes whether another
  device changed it, and downloads only the changes it has not read. On the
  iPhone, on mobile data, a hotspot or in Low Data Mode, it asks every 10
  minutes. An iPhone app that comes back after longer than that asks at once.
- After each change, the app waits a few seconds, then uploads the changed
  records as one small file. Uploads are at least 2 minutes apart, so the folder
  does not fill with files. When
  only read marks changed, as while scrolling Subscriptions, they wait up to
  10 minutes instead. Sync now and leaving the app upload at once.
- On Linux the core keeps glibc to two memory arenas. With the default, the
  millions of small allocations of a cycle over a large library left the core
  at several gigabytes of resident memory with under 1 GB in use.
- An upload goes to a temporary file first and replaces the sync file only
  once it is complete
  ([ADR 0006](../adr/0006-sync-uploads-move-into-place.md)).
- When the app closes, it uploads again. On the desktop the window closes at
  once and the upload finishes in the background, for at most 15 seconds;
  opening GoonCave meanwhile shows the window again.
- Once a day, the app writes a backup to the folder. The last 14 backups are
  kept; older ones are deleted.
- If the sync file is damaged, the next device that syncs merges the newest
  readable backup and writes a new sync file with its own records. Changes that
  reached only the damaged file come back from the devices that made them.

### The files in the folder

The reasons are in [ADR 0014](../adr/0014-sync-changes-as-small-files.md).

| File in `GoonCave/` | Holds |
| --- | --- |
| `library.json.gz` (the sync file) | Every record, up to the last fold. |
| `changes-<time>-<id>.json.gz` | The records one device changed and sent at that time. |
| `folded-<time>-<id>.json.gz` | Which changes the last fold put into the sync file. |
| `backups/<date>.json.gz` | The daily backup, with every record. |

- A device remembers in its database which files it has read, also after a
  restart. It downloads the sync file only when it is new to the folder, when it
  missed a change before the fold, or when an older app wrote the file.
- **Fold:** one device writes the changes into a new sync file and deletes them,
  once they are a day old, 200 files or 5 MB. It does not on mobile data or
  while the app closes.
- A record this device changed stays in its table `sync_unsent` until the folder
  has it, so a failed upload is repeated after a restart.
- An older app reads and writes only the sync file. It gets the changes of newer
  apps after the next fold.

## Backups by hand

- Settings → Backup & sync downloads a backup file with every shared record,
  and imports one. The records of files removed with their site stay out, so
  an import does not bring those files back.
- An import adds and updates records; it never deletes. Its records count as
  changes made at the time of the import, so they win over older ones and
  reach the other devices at the next sync. Favorite choices keep their own
  time instead; see Conflicts.
- Records of files the device does not have yet wait and apply when the files
  arrive.

## How records match across devices

- Each device gives a file its own random `files.id`. The same picture has a
  different `id` on every device.
- The content hash `files.sha256` is the same on every device. Synced records
  that belong to a file use `sha256` as their key.
- Records that do not belong to a file use their own natural key, listed in
  the table below.
- No synced key contains a `user_id`. A device has one owner.

## Conflicts

- The most recent change to a record wins.
- Every synced record therefore needs the time of its last change.
- A deleted record must leave a deletion marker with its time. Without the
  marker, the next merge would bring the record back from another device.
- A favorite choice (favorited or removed) carries the time it was made, not
  the time it was synced. Between two devices that removed and favorited the
  same post, the later action wins, even when the earlier one syncs last or
  comes from a backup. Both actions are records, so neither needs a deletion
  marker. A removal also cancels an older import that the device still owes.
  The reasons are in
  [ADR 0007](../adr/0007-synced-favorite-choices.md).

## What syncs

The table maps each table of the current database
(`core/migrations/`) to its sync key. "File" means the row's
`file_id` is replaced by that file's `sha256`.

| Table | Synced | Key across devices | Change time |
| --- | --- | --- | --- |
| `files` | Metadata only: `sha256`, `media_type`, `size_bytes`, `width`, `height`, `duration_ms`, `phash`, `gallery_at` (the Library date: when the content entered the library or was first made a favorite, whichever is older; the oldest one any device has wins, so every device shows the same order), `raised_at` (sent only when set: when the content was last uploaded or shared into GoonCave; the latest one wins over `gallery_at`, so content added again goes to the top of the Library on every device) | `sha256` | `updated_at` |
| `file_tags` (sources `WD14`, `MANUAL` and booru sites) | Yes | File + `tag` + `source` | `updated_at` |
| `file_tag_suppressions` (tags removed by hand) | Yes | File + `tag` | `created_at` |
| `file_votes` (Library stars) | Yes | File | `last_vote_at` |
| `provider_runs` (found sources from SauceNAO and Fluffle) | Latest `COMPLETED` run, including runs with no match. New imports are marked locally and do not consume a retry | File + `provider` | `completed_at` |
| `file_post_relations` (parent, children and pools) | Yes | File + `source` | `updated_at` |
| `read_marks`, scope `file` | Yes | File | `read_at` |
| `read_marks`, scope `post` | Yes, with the post History shows | Site + `remote_id` | `read_at` |
| `read_marks`, scope `opened` (files opened in the Library, for History) | Yes | File | `read_at` |
| `favorite_items` (booru favorites) | Yes | `provider` + `remote_id` | `updated_at` |
| `favorite_choices` (posts removed from or added to the favorites by the person, or removed by the duplicate policy) | Yes; a choice for a site this device lacks waits for the site | Site + `remote_id` | `changed_at` |
| `user_settings` | Only `blacklist.settings`, `duplicates.policy`, `shortcuts.bindings`, `subscriptions.tags`, `subscriptions.artists`, `source_automatic`, `source_targets`, `source_display`, `source_display_initialized`, `trash.enabled`, `explore.recentSearches` | `key` | Stamped by the sync |
| `user_settings` key `subscriptions.pools` (followed pools) | One record per pool, under its site's own ID on each device; a pool of a site this device lacks waits for the site | Site + `poolId` | Stamped by the sync |
| `user_booru_sites` | Name, engine, address, enabled and order; no credentials and no per-site automation switches. A site whose address or engine changes loses the credentials saved on each device | `preset_key`, or `base_url` for a custom site | Stamped by the sync |
| `tag_aliases` with source `custom` | Yes | `antecedent` | Stamped by the sync |
| `wd14_results` | Yes; a deleted result is not removed on other devices | File + `model` | Stamped by the sync |
| `trash` (deleted files and when they were deleted) | Yes | File | Stamped by the sync |
| `file_replacements` (a file replaced by a better copy of the same picture) | Yes | Old file | Stamped by the sync |

File sources shares its switch and preferred sites. The sync protocol retains
legacy visibility keys for older clients. Current clients ignore them. Custom sites
travel by address and take the receiving device’s site ID. A missing preference
stays unresolved until the site is available. Editing sites does not resend
the automatic search switch. Sync rejects non-boolean switch values. Removing
a shared result clears the match but preserves local attempt times. Update both
devices before relying on the switch. Earlier versions infer automatic search
from the presence of targets and ignore the switch.

### Never synced

| Data | Reason |
| --- | --- |
| `provider_credentials`; `username`, `api_key` and `session_cookie` in `user_booru_sites` | Booru credentials never leave the device. |
| `tag_aliases` with source `e621`, `tag_implications`, `tag_categories`, `tag_db_meta` | Each device imports them from the public tag export. |
| `folders`, `scans`, `files.path`, `files.thumb_path`, `files.folder_id` | Paths and folders exist only on one device. |
| `file_signatures` | Duplicate-check data each device computes from its own files. |
| `sync_folder_originals`, `sync_folder_state` | What this device last saw in the folder. |
| `sync_unsent` | The records this device still has to send. |
| `quality_checks` | The posts this device compared or queued for Keep the best quality, with what each post said about its file. |
| Records of a file no other device can open | The file was not synced; see Media files. |
| `duplicate_policy_runs`, `duplicate_policy_actions`, `duplicate_policy_requests` | Job history on one device. |
| `users`, `sessions`, `meta` | Accounts and login are removed. |
| `source_retries` | One manual retry per stopped file and available provider on this device. |
| `user_settings` keys not listed above (grid columns, the cache size, WD14, Debug info, the sync connection) | Chosen per device. |
| `cache_entries`, `cache_usage` and the `cache/` folder | What this device loaded from the sites; each device fills its own. |
| Optional statistics | Only the random activity.group seed is shared. The installation seed, last delivery and consent stay local. Changing folders clears the local group and waits for the new folder’s first successful sync. Incoming seeds must be UUIDv4. The seed can remain in the synced library and its backups after opting out. |
| Appearance (mode, accent, quick buttons) | Chosen per device; stored in the browser's local storage, not in the database. |

The choice under **Matching images** (`duplicates.policy`) is one for the whole
library. When it arrives from another device, this device applies it at once,
without its own preview, so two devices never resolve the same copies in
opposite ways. Custom sites in its preferred list travel by address.

## Media files

### In the sync folder

- **Sync files too** is a setting of each device. On, it uploads
  every original it has to the folder. It is off by default; the setting
  shows how much space the files need.
- A file's records (its metadata, tags, stars, sources, read marks and WD14
  results) leave the device only once another device can open the file: its
  original is in the folder, or it is a booru favorite. With the setting off,
  the other files and everything about them stay on the device. Settings,
  sites and favorites sync either way.
- The folder stores each original once, named by its `sha256`, and a
  thumbnail beside it.
- Turning the setting off stops uploads and keeps the copies already in the
  folder.

### On each device

- Every device shows every file it can open in the Library, with its
  thumbnail, tags, stars and sources, whether or not the original is on the
  device. A tile whose original is not on the device carries a cloud mark.
- For a GIF that is only online, the device can make an animated tile from
  a temporary copy from the sync folder or the favorite's provider. The
  original stays online and the tile keeps its still preview if conversion
  fails or the source is too large. It converts two GIFs at a time and stops
  the work of a tile that leaves the screen.
- A file missing on the device shows only while the folder holds its original
  or a booru favorite has it. Otherwise its records wait and it leaves the
  Library until an original comes back. Leaving the Library is not a deletion.
- **Keep every file on this device** decides what the device keeps. It is on
  by default on desktop and off on iPhone.
  - On: the device downloads every original it lacks.
  - Off: an original leaves the device once a copy exists elsewhere: in the
    sync folder or, for a booru favorite, on its site. The site counts only if
    a full favorites sync of the last 48 hours found the post in the account's
    favorites with its file. A favorite whose post was deleted stays, and the
    confirmation says how many do
    ([ADR 0013](../adr/0013-keep-files-of-deleted-posts.md)). A file opened in
    the last 24 hours stays, unless opening it downloaded it: that original
    leaves when the detail view closes.
- On iPhone the downloads of originals go on while the app is suspended or
  locked: the system downloads them and wakes the app to add each file. When
  the iPhone is full they stop with a message until a file fits again. A
  download that Google Drive refuses because its login ended, or because it is
  busy or got too many requests, is handed over again.
- When the owner connects another folder or disconnects, uploads to the old
  folder stop at once, and so does a sync in progress. It then starts over with
  the folder connected by then. Without one, it only finishes applying the
  records it had already received. Downloads of originals the iPhone still runs
  for the old folder stop too, and originals the old folder could not give are
  tried again.
- The detail view of a file has **Keep on this device**. It downloads the
  original and keeps it whatever the setting says.
- An original that is not on the device loads when it is opened: from the sync
  folder, otherwise from its booru favorite. For a favorite, if the folder has
  not said within 5 seconds whether it has the original, the site is asked,
  and the folder again if the site cannot give it. When neither has it, the
  viewer says why and offers to try again.
- A device never deletes an original that has no copy in the sync folder or
  on a booru.
- While the library scan runs, the device neither downloads nor frees
  originals: the scan may still find a file on disk.
- Before turning **Keep every file** on or off downloads or frees files, the
  setting shows how much and asks for confirmation.
- The Library filter **Downloaded only** shows the files whose original is on
  the device.
- Without a network the page heading says **Offline** and the Library stays on
  **Downloaded only**. History still lists everything: entries whose original
  is not on the device show an offline mark and do not open. Explore,
  Subscriptions and Pools say they come back on reconnecting.

## Deleting files

- Deleting a file removes it from the library on every device.
- The trash is on by default; the setting is shared by every device. A
  deleted file moves to the trash: it leaves the Library on every device, and
  keeps its originals, tags and stars. It can be restored for 14 days.
- Deleting a file removes it at once from the booru favorites where reverse
  sync is on. When a booru refuses, the delete fails with the booru's reason.
  Restoring the file does not add the favorite back.
- After 14 days the file is deleted for good. Each device removes it from the
  booru favorites it still holds where reverse sync is on, then deletes its
  own copy; the sync folder deletes its stored original.
- With the trash off, a deleted file is deleted for good at once.
- A file whose original the app removes from disk itself is deleted for good
  at once, with the trash on or off: a copy removed by the duplicate policy,
  or the downloaded copy of a favorite removed on its booru.

## Keeping the best quality

- With Settings → Extra → Keep the best quality on (it is off by default), each device
  compares its pictures, videos and GIFs with the posts they came from: the
  booru favorites that point at them, and the posts whose tags they have from a
  site. A post that shows the same file with more pixels, or as many pixels with
  less compression, replaces the file.
- The new file takes the old file's tags, removed tags, stars, read and
  opened marks, found sources, relations, favorites and Library place. The
  old file goes to the trash, or is deleted for good at once when the trash
  is off.
- A post that is not a favorite of the person replaces a file only while this
  device uploads its originals or no sync folder is connected: other devices
  could not get the new file otherwise.
- The replacement syncs as a `replaced` record from the old file to the new
  one. A device that applies it moves to the new file what still reaches the
  old file in the trash, also a star or tag another device gave the old file
  before it heard of the replacement. A file restored from the trash keeps
  what it gets after the restore.
- A video or a GIF is replaced only by one of its own format (MP4 by MP4,
  WebM by WebM, GIF by GIF). After the download its length must be within 2%
  of the library file's (a GIF's is the sum of its frame delays), its frames
  at a quarter, half and three quarters of the clip must be the same pictures,
  and its sound must match: both silent, or the loudness of 2 s around each of
  those moments within 2 dB on average. A copy without sound never replaces
  one with sound; a copy with sound may replace a silent one. A sound the device
  cannot read keeps the library file, so the copy is not downloaded again each day. A post whose site
  gives a length more than 2% off (e621, Danbooru) is not downloaded.
  Videos are replaced only when their post is known: a favorite, or a source
  SauceNAO finds. Fluffle does not index e621 videos, so a video added by hand
  rarely gets a source.
- Posts whose site gives no size are not replaced. Nothing is downloaded unless
  the site says its file is better, and nothing is downloaded when the library
  disk would keep less than 1 GiB free afterwards; that post waits for a later
  round with nothing recorded. The iPhone downloads videos and GIFs only on
  Wi-Fi, not on a phone's hotspot or in Low Data Mode; the progress says so
  while they wait. The iPhone cannot read WebM, so it leaves WebM files to a
  desktop.
- A favorite costs no request of its own: the favorites sync reads its post
  anyway and queues it only when the post says its file is better than the
  library file. A site with daily automatic sync and an account is checked
  this way every day, so a post whose file the site replaced with a better one
  is seen within a day. A favorite on another site is compared once. A
  favorite GoonCave downloads counts as compared with its own post, and a post
  whose site gives no size is never asked again.
- A post that gives as many pixels in as many bytes as the library file is
  that file, so it is not better, even when the format of a file known only
  from sync is unknown.
- Opening a picture whose original is not on the device downloads it from the
  sync folder; otherwise from the favorite whose site last said its file is
  this very file, then from the others. A better copy found by the favorites
  sync then replaces it at the next comparison round.
- The progress bar in Extra counts only the files this device holds, and
  the outcomes are those of their posts; the files whose original is on
  another device are compared there. The Replaced row counts the replacements
  of every device, as the list of the latest ones.
- A post found by tagging is compared once, then again every 90 days. A post on
  a site turned off waits until the site is on. A comparison that fails is
  tried again after a day; a site that does not answer, is down or asks for a
  pause is left until the next round, with nothing recorded.
- Each device compares while GoonCave is open and has not been used for a few
  seconds, at most one post a second, until nothing is left; then it looks for
  new posts every 30 minutes. The iPhone app also compares in the long
  background window iOS gives while the phone charges.

## Removing a site

- Removing a site in Settings → Sites removes the library posts linked to
  it: the files its favorites point to, unless another site that still exists
  is linked to the same file.
- Posts whose original is not on the device (online-only) are removed
  without asking. Posts downloaded on the device are kept or deleted, as the
  person chooses in the dialog. Kept files stay in the library without the
  link to the site.
- The removal syncs as the site's deletion. A device that applies it removes
  the site's online-only posts and keeps every downloaded file: it cannot ask
  its owner. A device that was offline does the same when it comes back.
- Deleted posts do not go to the trash. The trash is shared, and a trashed
  file would be deleted on devices that downloaded it. Each device removes its
  own rows, and the file's sync record on that device is marked removed so it
  does not bring the post back, even when the sync folder stores the original.
- A new device that applies the site's deletion before it has any file cannot
  tell which files belonged to the site. It shows them until they are deleted.
- Tags and relations saved under a custom site's own ID are removed with the
  site.

## Heavy work is shared

- WD14 tagging and source matching run once per file, on any device.
- A device skips a file that another device has already tagged or matched.
  It learns this from synced `wd14_results` keyed by file SHA-256 and model
  revision, including a completed result with no tags, and the synced
  `provider_runs` rows. Local `wd14_applied` rows are rebuilt when applying
  a result to each local copy. The tagging enable flag and model cache stay
  on the device; importing metadata does not grant download consent.
- Desktop apps work while their window is open.
- Phones process only the files that are left. They work in resumable chunks
  inside iOS background tasks.

## How the core closes the schema gaps

The shared tables were not built for sync. The core keeps them unchanged and
stores the sync state beside them, in `sync_records`:

- Change times and deletion markers. Each cycle exports the shared records
  written since the last cycle (only the files a write touched) and compares
  them with `sync_records`. A new or changed record gets the
  current time; a record that disappeared gets a deletion marker with the
  current time. This covers tables without a change time (`user_settings`,
  `tag_aliases`) and writes that delete and reinsert rows.
- A record whose file or site this device lacks is not a deletion. It stays
  in `sync_records`, waiting, and is applied when the file or site arrives.
- Records of a site removed here also stay waiting, so adding the site again
  brings them back.
- Waiting records are normal, so Settings → Backup & sync does not show them.
  Their count is in the log on Settings → Report issue, by cause: files not
  here, sites not here, other. It leaves out files deleted here and sites
  removed here.
- `sync_folder_originals` (per device, not synced) lists the originals the
  folder held at the last listing. A file is compared and exported only when
  that list, a booru favorite or an earlier file record in `sync_records`
  names it. A file left out is skipped, not deleted, so it leaves neither
  records nor deletion markers in the folder. A file the folder already knew
  keeps syncing, even after its original leaves the folder.
- Site keys. A custom site's random id becomes `url:<base_url>` on export and
  the local id again on import. Read marks of posts and favorite choices use
  the site key instead of `<siteId>`.
- Favorites carry the file's `sha256`; each device points the favorite at its
  own copy of that file.
- `provider_runs`: only the latest `COMPLETED` run per file and provider is
  shared. A `FAILED` run stays on its device, so other devices retry.
- Copies of one file on a device share one record; the oldest copy, the
  latest star or the latest read mark speaks for them.
- A device connecting to a folder for the first time takes the folder's
  version of each shared record, then adds what only it has. A later favorite
  choice of its own stays and reaches the folder.
