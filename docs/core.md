# Rust core development

The Cargo workspace contains `gooncave-core` in `core/` and
`gooncave-desktop` in `desktop/shell/`. The core owns SQLite and the
local HTTP API. The desktop window is Electron, in `desktop/electron/`
([ADR 0004](../adr/0004-flatpak-desktop-and-device-sync.md)). It starts
`gooncave-desktop`, the core process, which embeds the built React assets and
serves them on a loopback port. The two talk over the core's stdin and stdout;
`desktop/shell/src/main.rs` lists the messages.
Closing the window quits the app: the core stops after it uploads pending
changes to the sync folder. Quitting
waits for pending core requests to finish, with a 30-second limit. Startup failures display a native dialog
with storage and running-instance recovery guidance.

## Available behavior

The app opens the gallery without login. It shows the pictures and videos
in the library folder, with thumbnails, the file detail, stars and deletion.
You can add tags and categories to files, remove tags, and search with booru
syntax. Autocomplete uses the active library's canonical tags. Appearance
stays on the device in browser storage. Extra settings, keyboard shortcuts
and the blacklist are saved in SQLite. Explore searches the nine booru engines;
Accounts configures their addresses and device-only credentials. Favorites import and remote add/remove work for e621/e926, Danbooru,
Gelbooru/Rule34, FurAffinity and Szurubooru. Remote votes work on e621/e926,
Danbooru and Szurubooru. e621-type sites are read in both post formats of
their API, the wrapped v1 and the bare v2 that e621 and e926 send since
November 2026, with `mode=extended` so tags keep their categories. Subscriptions save followed searches and
FurAffinity's watchlist in one feed, synced in the background. File source matching uses Fluffle
and SauceNAO and refreshes tags from configured booru sites. Optional WD14
tagging runs on Linux x86-64 computers with AVX2 and on the iPhone. The gallery stacks visual
copies into one tile, and a confirmed duplicate policy resolves them. Device
sync through Google Drive or a WebDAV folder shares tags, stars, favorites, read marks,
sources and settings; media files are not copied yet.

The browser suite is `tests/`: `core-foundations`, `core-library` and
`gallery-scroll-restore`.

## Storage and migrations

The desktop stores its data in `app.gooncave.desktop` inside the user data
directory (`$XDG_DATA_HOME`, which the Flatpak sandbox maps to
`~/.var/app/app.gooncave.desktop/data`). The development command uses `storage/core/`.
Each contains `library.sqlite`, the `thumbnails/` cache of library files and
the `cache/` folder described in [Cache of site answers](#cache-of-site-answers).

The core embeds the SQL files in `core/migrations/`
at compile time. It applies missing migrations before serving requests,
inside one transaction, and verifies SHA-256 checksums on later starts.
An interrupted or failed upgrade rolls back that transaction. Add new
SQL files for schema changes; never change existing migration files.

Two local preview builds shipped different versions of 0052. The core
recognizes the exact second checksum only with the original 0052 SQL.
Migration 0053 creates the replacement trigger if missing. Both histories
remain intact and any other change still prevents startup.

The reference schema still has `users`, `sessions` and `user_id` foreign
keys. One internal `device-owner` row satisfies those foreign keys.
There are no login, registration or session endpoints. This row is not a
booru account and is not a synchronization identity.

## Library folder

The library is one folder: `library` inside the desktop's data directory
(`~/.var/app/app.gooncave.desktop/data/app.gooncave.desktop/library` in the
Flatpak), `storage/library/` for the development command. The core creates it
when missing and stores its path as the owner's `libraryRoot` on every start.
Earlier desktop versions kept the library in `gooncave` inside the XDG Pictures
folder. On the first start of this version, `Database::open_moving` moves those
files into the new folder and rewrites the paths in `folders`, `files` and
`favorite_items`. A rename is used when both folders are on one file system;
otherwise every file is copied, checked by size, and the old folder is deleted
only after the records point to the copies. If a copy or the rewrite of the
records fails, the files go back and the library stays in Pictures until the
next start.
The folder itself is the "Main library" folder row; each direct subfolder is
another folder row. A subfolder removed or renamed on disk loses its row and
its file rows on the next scan. There is no endpoint to add or remove
folders: create or delete a subfolder in the file manager.

The gallery reads files added to the library folder on disk. Settings has
no folder-management page, and the gallery has no manual upload controls.
The interface checks completed scans every five seconds and appends newly
discovered files after the files already shown. If the core opens the same
database with another library root, the previous root's records remain
stored but cannot be browsed, opened, uploaded into or deleted through the API.

The core scans at startup and then every minute (`library::RESCAN_INTERVAL`).
A scan imports new files, re-reads files whose size or modification time
changed, and removes rows of files that are gone. Symbolic links are skipped. Files are matched by extension: images
`jpg jpeg png gif bmp webp tif tiff avif`, videos
`mp4 mov avi mkv webm wmv flv m4v`.

Media is read with `ffmpeg` and `ffprobe`, which must be on `PATH`. The GNOME
51 runtime of the Flatpak includes both. Thumbnails fit a 400-pixel box;
pictures narrower than 1:2 are cropped to 1:2 from the top. Local GIFs get
a JPEG poster and a silent preview of up to 120 frames. Desktop encodes
VP9 WebM and iPhone encodes H.264 MP4. A GIF whose original comes back to the
device gets only the poster, so opening it does not wait for the conversion;
its tile, or a later scan, makes the missing preview from the original.
An original that comes back keeps the size, image hash and thumbnail its file
already had, so opening it does not decode the picture again; a missing or
weaker thumbnail is made from the original.
Library and Explore attach the preview
near the viewport. The poster stays available for reduced motion and when
the video cannot play. Video files get a still frame chosen near the middle.
Photos are rotated by their EXIF orientation. The image hash is an 8×8
average hash computed by FFmpeg. A file FFmpeg cannot read gets no thumbnail; it is tried
again after the app restarts or when the file changes. A favorite without a
thumbnail gets its site's preview. If its original is on the device, the site is
asked without waiting for the sync folder.

## Duplicates

A scan compares files of the same media type whose shapes are within 3%. Each file
gets a 96×96 grayscale signature made by FFmpeg; a video gets one from three
frames spread over its length. Signatures are cached in `file_signatures`
and recomputed when the file's SHA-256 changes. Two pictures of the same size
match when their mean pixel difference is at most 0.05% and no sample differs
by more than 10 of 255 levels. Copies at different resolutions, and videos of
the same size, can also match within the wider site-preview tolerance.

The scan reads each file from disk, so it leaves out files whose original is
not on the device. On a device that does not keep every file (the iPhone by
default) Settings → Matching images links to **Keep every file** in Backup &
sync; the chosen option still applies to the whole library, a device that keeps
every file finds the copies, and its result reaches the others by sync.

On that page, **Match by thumbnail** (`duplicates.thumbnails`, after a
warning) lets the scan read the thumbnail of a picture whose original
is not on the device. A device that keeps every file compares the originals,
so there the switch is greyed out with the reason and a link to Backup & sync. A thumbnail signature is cached apart from the
original's, and a pair with a thumbnail matches only within the site-preview
tolerance. Videos stay out: one frame cannot tell two clips apart. The library
stacks these copies, but the policy leaves their group unchanged and counts it
in the run's `needsAttention`, because a thumbnail is not sure enough to delete a
file or a favorite for.

A confirmed policy keeps the largest file of each group, points the kept
favorites at it, removes favorites on other sites with `preferred_only`, and
deletes the other copies for good on every device, without the trash. A
group whose file to keep is gone or in the trash when the run reaches it is
skipped. Only the background worker applies a policy. While the policy is on, a library
change, a finished favorites sync or a new source match queues another run.
A run interrupted by closing the app is marked failed and runs again on the
next start.

## Database connections

The core opens the library database with three connections (`core/src/db.rs`):

- `Database::call` is the only one that writes. Every screen waits on it, so
  each use must be short.
- `Database::read` is for screens' slow reads, such as the gallery list.
- `Database::background_read` is for the slow reads of sync and of every other
  background job. After a start these read most of the database from the disk.

When a job holds one of the first two for more than a second, the log says for
how long and names the code.

## Sync

Settings → Backup & sync connects Google Drive or a WebDAV folder, one at a
time. `remote_folder::Folder` is the folder either way; `drive.rs` and
`webdav.rs` are the two clients, and `google.rs` signs in. A WebDAV address must use
`https://`, except on this computer or a private network address, because the
password goes with every request. The core keeps
`GoonCave/library.json.gz` there: every shared record with the time of its
last change, as described in [sync.md](sync.md). A cycle exports the shared
tables, compares them with `sync_records` (the last known state) and stamps
what changed, so writers in the core need no sync code. An SQLite update hook
marks writes to shared tables, and temporary triggers on the main connection
name the file each write touched, so a cycle compares only the records of
those files plus the small kinds that changed. The first cycle, a new active
folder, a site change or a failed stamp compares everything. The upload starts
after 5 quiet seconds. The
core reads the folder on start, after connecting and on Sync now, uploads
when it closes (the desktop shell calls `Database::upload_before_close` when its
last window closes, before shutdown blocks the main loop), writes `GoonCave/backups/<date>.json.gz` once a day and keeps
14. A write uploads the whole file to a new name
(`GoonCave/upload-<date>-<id>.tmp`) and then moves it over the old one, so an
upload cut halfway leaves the old file whole
([ADR 0006](../adr/0006-sync-uploads-move-into-place.md)). The daily backup
deletes such uploads once they are more than a day old. The move uses the old
file's ETag, so two devices uploading at once merge again instead of
overwriting each other. A failed cycle retries after a minute;
changes made meanwhile wait for that retry. Changes travel in small files
beside the sync file, which is rewritten about once a day
([ADR 0014](../adr/0014-sync-changes-as-small-files.md)). A damaged sync file is rebuilt
from the newest readable backup and this device's records.
A remote record that cannot be applied is logged and waits; the others still
apply. A synced site that changes address or engine loses the credentials
saved on this device.

The same page downloads and imports a backup file in the snapshot format. An
import counts as changes made now: it adds and updates records and never
deletes. Records of files the device lacks wait in `sync_records` and apply
when the files reach the library, with or without a connected folder.
Records that need a site removed on this device wait too. The page tells how
an import is going, and never how many records wait: that count is in the log
on Settings → Report issue.
Backup files and the folder's snapshot are read one record at a time into a
temporary table, so an import of 760,000 records stays under 100 MB. Of the
snapshot, only the records newer than this device's are then held in memory
to be saved. Waiting
records are applied 5,000 at a time, and only after the waiting records, the
files or the sites changed since the last try.

## HTTP contract

The listener binds to `127.0.0.1`. The desktop chooses an available port on
first start and saves it in the device-only `meta` table. Later starts use
that port so the browser origin, appearance and saved browsing state stay
the same. Opening the desktop app again while it runs brings its window to
the front. If another application occupies the port, startup fails with
recovery guidance; it does not silently switch origins.
The frontend and API share that origin. Host, Origin and Fetch Metadata
checks reject requests from other websites. No remote listener or CORS
allowlist is enabled.

| Endpoint | Behavior |
| --- | --- |
| `GET /health` | `{ "status": "ok" }` |
| `GET /report` | `{ "version", "commit", "platform", "schema", "jobs", "log", "logging" }`: the app version, the commit it was built from, the operating system and architecture, the newest database migration, one line per background job with states and counts only, and the newest 200 lines of the app log. The core keeps two files of at most 128 KiB, `app.log` and `app.log.1`, in the data folder, and removes addresses, paths, file names, quoted text, secrets and hashes before writing. Each run starts with a line naming the version, and a panic adds a line with its source file and line. `logging` says whether logs are on |
| `POST /report/logging` | `{ "enabled" }` → `{ "logging" }`: turns logs on or off for this device, kept as the file `log-off` in the data folder. Off, the app writes no line to its log and prints none to stderr; lines already in the log stay. Lines from before the data folder is known are printed, and so are the desktop window's own lines while the core is not running. What Chromium and the system print themselves is not affected |
| `POST /report/window-error` | Adds `{ "message" }` to the app log, for errors of the web page |
| `GET /device` | `{ "user": profile }`; the profile has the existing owner fields and `capabilities.library`, `capabilities.boorus`, `capabilities.favorites`, `capabilities.favoritesAutoSync`, `capabilities.subscriptions`, `capabilities.duplicates`, `capabilities.autoFavorite`, `capabilities.tagRefresh`, `capabilities.sync`, `capabilities.browserSignIn`, true in the desktop and iPhone apps, where FurAffinity and Rule34 sign-in opens a window or a sheet |
| `GET/PUT /settings/extra` | Existing boolean settings and `maxGridColumns`, an integer from 0 through 12; PUT is a partial update |
| `GET/PUT /settings/shortcuts` | `{ "bindings": { "action": "key" } }`; at most 64 entries, names and keys from 1 through 32 characters |
| `GET/PUT /settings/blacklist` | `tags` (at most 500 strings, each from 1 through 100 characters), `applyToExplore`, `applyToGallery`, `applyToSubscriptions` (off by default, also for a setting saved without it); PUT is a partial update |
| `GET /files` | `{ files, total }` with `folderId`, `mediaType`, `location` (`LOCAL` for originals on this device, or `REMOTE`), `limit` (1–1000), `offset` and `sort` (`mtime_desc`, `mtime_asc`, `rated`, `random` with an optional `seed`; default newest import first). `mtime_*` and the ties of `rated` follow `gallery_at`, the date the content first entered the library or was first made a favorite, whichever is older, or the last time it was uploaded or shared again, which is the same on every device. Each duplicate scan gives the copies it finds the oldest date among them, except content uploaded or shared again, so a copy from another site is not shown as new. `tags` supports required terms, `~` alternatives, `-` exclusions, `score:` (or `stars:`) comparisons, `parent:any` and `pool:any`; at most 60 terms and 16 KiB |
| `DELETE /files/{id}` | Deletes the file from disk, its row, read marks and an unshared thumbnail |
| `POST /files/{id}/star` | `{ "value": 1 }` gives a star, `-1` takes one back; one change per file every 24 hours, never below 0. A refused change returns HTTP 409 with the current `stars` and `nextStarAt`. Stars are stored in `file_votes`, the name synced devices share |
| `GET /files/{id}/tags` | Stored tags minus removals, derived implied tags and favorite source links |
| `POST /files/{id}/tags/manual` | Add a tag or change its manual category; normalise names and resolve aliases |
| `POST /files/{id}/tags/suppress` | Remove 1–64 canonical tag names; delete manual rows and suppress provider rows |
| `DELETE /files/{id}/tags` | Clear the file's stored tags |
| `GET /files/{id}/relations` | The parent/child group of the first post the file was saved from (its favorites) on an enabled site that has one, looked up on the booru when the panel opens; the file's own post is marked `isCurrent` |
| `GET /files/{id}/pools` | The pools of the first post this file was saved from on an enabled site that is in one |
| `GET /files/{id}/source-text` | `{ sources: [{ siteName, sourceUrl, title, description }] }`: the text of the posts this file was saved as a favorite from, read live from enabled sites. Only e621-type sites, Philomena and FurAffinity have this text |
| `GET /files/{id}/comments` | Comments of every post the file was saved from on an enabled site that publishes them, as `sources` of `{siteName, sourceUrl, comments}` with comments in the shape of `/explore/post-comments`. Posts without comments are left out. An error only when a site failed and no source has comments; `supported` is false when no site applies |
| `GET /files/{id}/site-info` | The site's facts about the first post the file was saved from (`uploader`, `postedAt`, `rating`, `score`, `favorites`, `engine`), read from `favorite_items.site_info`. Favorites sync writes it on import and every full sync refreshes it from the pages it already reads, so files saved earlier fill in without extra requests; `info` is null when none is stored |
| `GET /files/{id}/providers`, `POST /files/{id}/providers/{provider}` | Saved Fluffle/SauceNAO matches, the next automatic search, and serialized, cancellable image searches |
| `POST /files/{id}/tags/refresh`, `/matches/remove` | Refresh tags from trusted sources or remove an incorrect match and refresh remaining sources |
| `GET /sources`, `PUT /sources/settings`, `POST /sources/cancel` | Preferred sites, automatic search, progress and cancellation |
| `GET /files/{id}/content` | Streams only a recorded file inside its selected local folder, with HTTP byte ranges, ETag validation and stale If-Range recovery. `download=1` adds an attachment `Content-Disposition` |
| `GET /thumbnails/{name}` | A cached thumbnail referenced by a file in the active library. For a GIF poster, `?motion=1` serves its platform video preview with byte ranges when available. |
| `GET /folders` | The library folder and its direct subfolders, with `status` (`IDLE` or `SCANNING`) and `lastScanAt`. `POST /folders` and `DELETE /folders/{id}` return HTTP 400 with guidance |
| `GET /library/version` | `{ version }`: a number that changes on every write to what the gallery shows (files, tags, stars, favorites, relations, trash, folders), from any job, sync or screen. Only a change means something; the gallery polls it every 3 seconds and refetches its files when it moves |
| `GET /library/progress` | `{ scanning, files, found, waiting, waitingFor }`: whether a library scan runs, files in the library, media files the latest walk found on disk, and synced or imported records that still wait, in all and by cause (`missingFiles`, `missingSites`, `other`). Records of files deleted here or of sites removed here do not count |
| `POST /folders/{id}/uploads` | Multipart upload, at most 500 MiB. A taken name is saved as `name (2).ext`, `name (3).ext`…, and a name longer than 255 bytes is shortened to fit. Each file is refused when its type is unsupported or its bytes do not match its extension. Up to four files are processed at once; `rejected` is not in upload order |
| `POST /read-marks`, `DELETE /read-marks?scope=` | Scope `file`, `post` or `opened` (a file opened in the Library); 1–500 keys of 1–256 characters. For `post`, optional `posts` maps a key to the post Explore showed; the core keeps its own fields (no tags), and a copy that is not that post is left out of History |
| `GET /read-marks/history?sites=&cursor=&limit=` | Read posts that have a saved copy and files opened in the Library (`siteId` `library`), newest first: `{posts, nextCursor}`; `limit` 1–100, default 40; posts of deleted sites are skipped |
| `GET /tags/suggest` | `{ suggestions: [{ tag, files }] }`; normalised `q`, `limit` 1–50 (default 10), `scope=library` or `vocabulary`. Library suggestions count active files, exclude removed tags and rank prefix matches first |
| `GET/POST /booru-sites`, `PUT/DELETE /booru-sites/{id}` | Manage up to 32 public sites, listed by name (A to Z, case ignored; Explore and source matching use the same order). A new site has Automatic sync and Auto-favorite source matches on unless the request turns them off. Responses expose only whether API keys and sessions are saved, and `access`: what the site last answered, kept in `site_access` from Explore searches, favorite changes, refused favorites syncs and `/test`, over what the saved credentials show (a missing credential wins). Only answers about the account count: an outage, a lost connection, a post the site no longer has or a search it finds too long changes nothing, and an answer that arrives after the site's address or credentials changed is dropped. Saving the address, engine or credentials, here or through sync, forgets them (see `/test`). `DELETE` also removes the library posts linked to the site; `?downloaded=keep` (default) keeps files downloaded on this device, `?downloaded=delete` deletes them |
| `GET /booru-sites/{id}/removal` | `{onlineOnly, downloaded}`: posts removing the site deletes without asking, and posts downloaded on this device; HTTP 404 for an unknown site |
| `GET /booru-sites/engines`, `POST /booru-sites/detect` | Nine engines and suggested addresses; detect known addresses or probe public APIs |
| `POST /booru-sites/{id}/test` | Checks without changing remote data, and keeps the answer for `GET /booru-sites`: one search, then the account page when a sign-in is saved, checked even when the search fails (FurAffinity needs a post from the search, so its sign-in is then `unchecked`). Returns `read`, `favorites` and `login`, each `{state, message}` with `state` `ok`, `missing` (a credential is not saved; `message` names it), `refused` (the site said no) or `unchecked` (with the reason when the site could not be reached); `favorites` and `login` are `null` for an engine without them. Rule34 or Gelbooru answering "Missing authentication" reads as `missing` with "needs your User ID and API key", not as an unexpected answer. `booru_favorites::missing` decides which credential favorites lack, for this check and for every favorites request |
| `POST /booru-sites/{id}/sign-in` | FurAffinity and Rule34 only, desktop and iPhone apps only: opens a sign-in window and returns `sessionCookie` and `username` when the person signs in, or both `null` when the window is closed; nothing is saved until the frontend sends them to `PUT /booru-sites/{id}` |
| `POST /booru-sites/{id}/tags/refresh`, `GET /booru-sites/tags/refresh`, `POST /booru-sites/tags/refresh/cancel` | Start, read or stop a re-read of the site's posts whose stored tags have no categories; `started` or `busy` with `progress`, HTTP 404 for an unknown site |
| `GET /explore/posts` | Search selected enabled sites with `tags`, `sort` (`new`, `hot`, `popular`), `window`, UTC calendar `date`, `page` (1–1000), `limit` (1–100); errors are reported per site. FurAffinity answers with its own page size whatever `limit` asks, and every post of it is returned. Posts from e621-type sites and Philomena carry `description`, so opening one asks the site nothing for it; `/explore/post-text` remains for the others; e621 posts also carry `commentCount`, and a post with 0 asks nothing for its comments |
| `POST /explore/vote` | Set an up/down vote or remove the current account's vote; repeated identical requests preserve its score |
| `GET /explore/post`, `/post-tags`, `/post-text`, `/post-comments`, `/post-relations`, `/post-pools`, `/pool` | Single posts, categorized tags, descriptions, comments, related posts and pool pages in reading order. `/post-comments` lists a post's comments oldest first (`id`, `author`, `body` as the same Markdown subset, `score`, `createdAt`) for e621, Danbooru, Moebooru, Philomena and Gelbooru-type sites; `supported` is false for the others (FurAffinity, Sankaku, Shimmie, Szurubooru). `/post-text` returns the description as one Markdown subset (bold, italic, underline, strike, links, `\|\|spoiler\|\|`, nested `>` quotes); e621 DText is converted, Philomena Markdown is passed through |
| `GET /explore/media/{filename}` | Signed media links: pictures are answered whole and kept in the cache; video streams with byte ranges and is not kept. At most four FurAffinity transfers and sixteen for other sites at once, 25 MiB per image or 500 MiB per video. For a signed GIF, `motion=1` returns the platform video preview in one response, with two conversions at a time, and keeps it |
| `GET /cache` | `{ bytes }`: the size of the cache of site answers on this device |
| `GET /update` | `{ "current", "latest", "newer", "notes", "installs", "url" }`: the running version, the tag of the latest GitHub release or null when it is unknown, whether it is newer, its Markdown notes, whether this app installs updates itself, and the releases page. GitHub is asked at most once a day |
| `GET /update/install` | `{ "state": "idle" \| "installing" \| "ready" \| "notReadyYet" \| "failed" }`, with `percent` while installing. HTTP 501 where the app cannot install updates |
| `POST /update/install` | Starts the install unless one runs or has finished; answers like the GET |
| `POST /update/restart` | Closes the app and opens the installed version once, even on repeated requests; refused unless the state is `ready` |
| `GET/PUT /settings/explore` | `recentSearches`: up to 20 Explore searches, newest first, 1–2000 characters each; shared between devices |
| `POST /explore/gallery-matches` | `posts` (at most 100: `key`, signed `matchPreviewUrl`, `width`, `height`, `fileExt`) → `keys` of posts whose picture is a library favorite. Empty unless the duplicate policy is `favorite_all`; unsigned links, GIFs, videos and failed downloads are left out |
| `POST /explore/copies` | `posts` (at most 100) and `earlier` (at most 5000, the posts already in the grid), each `key`, signed `matchPreviewUrl`, `width`, `height`, `fileExt`, `uploader` → `copies`: pairs `[key, otherKey]` where a post of `posts` shows the picture of a post of `earlier` or of one before it in `posts`. Two posts of one uploader on one site are not compared. Each picture's samples are kept in the cache, so an earlier post is not downloaded again. The comparison stops after 2.5 seconds; pictures not read by then are in no pair, and the log says how many |
| `POST /explore/favorite`, `/explore/unfavorite` | Change the remote favorite and save/remove its managed local copy; body contains `siteId` and `remoteId`. Media URLs are resolved from the original post. The request is recorded in `pending_favorites` before the site is asked and cleared once the file is in the library; the core finishes the leftover rows when it starts, and drops one that can never be saved, such as a post the site deleted. Unsupported auto-voting returns `voteError` without undoing the favorite |
| `GET /favorites/sync/status`, `POST /favorites/sync`, `/favorites/sync/cancel` | Background import, bounded pagination, progress, per-site errors and cancellation; optional `providers` selects site IDs or preset keys. `deleteMissing=true` removes only managed copies after a complete, error-free remote listing, and only those a second listing, read without downloads, also lacks |
| `GET /credentials`, `PUT /credentials` | Device-only SauceNAO API key; reads return only whether a key is saved |
| `GET /settings/subscriptions`, `/settings/subscriptions/tags` | Saved searches; the full settings response also returns `artists` and first syncs each enabled FurAffinity watchlist with them (two ways), listing failed accounts in `artistErrors` (`siteId`, `siteName`, `error`) and, in `siteHits`, the ids of the enabled sites where each search and artist has results (from the newest 2000 saved posts of each site, no request; FurAffinity sites count an artist held at the last watchlist sync), and in `artistSearches` the saved searches that name one artist: a single plain tag that `tag_categories` or a library file calls an `artist`, or that neither knows. They stay searches, not followed on FurAffinity; a refresh running at that moment skips the sync |
| `PUT/POST /settings/subscriptions/tags` | Replace searches (`tags`) with PUT, or add one entry with POST: a normalized tag (`tag`) or a search kept as typed (`search`); up to 500 searches of 100 characters. POST answers `tags` and `artists`. A single plain name (no spaces, `~`, `-` or `:`) that is an artist is followed as an artist, as `POST /settings/subscriptions/artists` does: it is an `artist` in `tag_categories`, an `artist` tag of a library file, or sent with `artist: true`. Every other entry is a saved search. Tags are never watched on FurAffinity |
| `POST/DELETE /settings/subscriptions/artists` | Follow/unfollow an artist (`artist`) in GoonCave's list and return the full settings response at once, with an empty `artistErrors`; the sync to each enabled FurAffinity account (watch/unwatch, confirmed by rereading the artist page) starts after the answer, and several changes made while one sync waits share it. Artists also run as searches on the other sites. The sync runs on `GET /settings/subscriptions`, after these calls and in every refresh: a change on FurAffinity since the last sync is copied into the list, a change in GoonCave is copied to FurAffinity, and the first sync only imports. A failed account keeps the change and retries on the next sync. An artist FurAffinity does not know (HTTP 400, "This user cannot be found.") moves from the artists to the saved searches, so the boorus keep searching it; it is no sync error |
| `GET/POST/DELETE /settings/subscriptions/pools` | Followed pools of existing sites: `siteId`, `siteName`, `poolId`, `name`, `postCount`, `coverUrl`. POST/DELETE take `siteId` and `poolId`; POST reads the name, page count and first-page preview from the site (e621 and Danbooru only); up to 500 pools. Synced between devices |
| `GET /explore/subscriptions` | The saved feed, newest first: `sites`, opaque `cursor`, `limit` 1–100, `unread=1` to leave out read posts; returns `posts`, `hasMore`, `nextCursor`, `newestAt` (sort date of the first post, seconds) and `siteErrors`. Without a cursor it starts at the newest post and reads searches never read; when the saved posts do not fill the page, it syncs the searches not read in the last five minutes before reading older posts, and once the page is ready it starts that sync in the background |
| `GET /explore/subscriptions/new` | `after` (a feed's `newestAt`), `sites`, `unread=1`; returns `count`, the saved posts newer than `after` |
| `GET /explore/subscriptions/progress` | `read` and `total`: the searches the running feed sync has read and has to read, and `sites`: the names of the sites it reads; all null when no sync runs. `total` is 0 while a feed page reads older posts of `sites`. `slowSites`: the sites whose searches take more than twice their usual time on this device; `slowConnection`: every site measured, two at least, is that slow. The feed names the sites and shows the count as a progress bar while its first page waits, and names them under Show more while it reads older posts |
| `POST /duplicates/scan/start`, `GET /duplicates/scan/status`, `POST /duplicates/scan/cancel` | Background scan for visual copies. Files of one media type whose shapes are within 3% are compared; copies at different resolutions use the site-preview tolerance, and the duplicate policy keeps the largest. Optional `mediaType`, `pixelThreshold` (0–1, default 0.0005; mean difference, and no single sample may differ by more than 10 of 255 levels; two files of one size also match up to a mean of 0.01, the difference between two encodings of one picture), `sampleSize` (8–256), `videoFrames` (1–8), `maxComparisons` (1–100000). A running scan answers `busy` |
| `GET /duplicates/favorites/recheck` | `{running, percent}`: whether the one-time repair of favorite links is running and how many of the files it must settle are settled (0 to 100, kept in `favorite_link_checks`, so it survives a restart). The core starts it at launch until it has run to the end (recorded in `meta` as `favorite_links.checked`). For each library image linked from more than one post it downloads every post's preview and removes the links whose picture is not the file's (same test as `/explore/gallery-matches`). Only posts of the file's exact width and height are judged; others stay, and a file where no linked post matches keeps all its links. Posts a site would not show are tried again after 30 minutes; after 4 rounds the repair is recorded as done anyway. A stop part way resumes on the next launch, skipping settled files. It starts a file only after the app has made no request for 3 seconds, so screens the person opens are not queued behind its downloads. After each round a full favorites sync starts, so posts that lost their link are downloaded again. Posts of sites that are turned off or read through the browser engine (FurAffinity, Gelbooru) and GIF or video posts are left alone. A picture counts as the same when its sample matches the file with no sharp difference. Migrations `0029` and `0030` clear earlier checks so the repair runs again. |
| `GET/PUT /duplicates/settings` | Saved policy; PUT accepts only `{ "enabled": false }` |
| `GET/PUT /duplicates/thumbnails` | `{ "enabled": bool }`: whether scans read the thumbnail of a picture whose original is not on this device |
| `GET /sync/settings`, `PUT /sync/settings`, `DELETE /sync/settings` | Read the connected folder, connect a WebDAV folder or disconnect: `{ url, username, hasPassword, googleAccount, googleAvailable, onlyInFolder }`. `googleAccount` is set for Google Drive and `url` for WebDAV, never both. `onlyInFolder` counts the files that leave the Gallery with another folder, without those in the trash. `PUT` takes `{ url, username, password? }`, checks the folder before saving and, when `password` is left out, keeps the saved password if the address stays on the same server (scheme, host and port). The password is never returned |
| `POST /sync/google`, `GET /sync/google`, `DELETE /sync/google` | Start, follow or cancel a Google sign-in. `POST` returns `{ open }`, the page to open in the browser, or null when the iPhone shows it. The others return `{ waiting, error }`. The desktop core receives the answer on a random `127.0.0.1` port for at most 5 minutes. The folder connected before stays connected until the sign-in ends well |
| `GET /backup`, `POST /backup` | Download the backup file (`application/gzip`), or import one as the multipart field `file`: `{ applied, waiting }`, where `waiting` counts records whose file this device lacks. HTTP 400 for a damaged file or one from a newer GoonCave |
| `GET /sync/status`, `POST /sync/now` | `{ state: off\|idle\|syncing\|error, lastSyncAt, error }`; `POST /sync/now` reads the folder at once and returns HTTP 400 without a connected folder |
| `POST /duplicates/policy/preview`, `/confirm`, `/retry`, `GET /duplicates/policy/status` | Plan a policy (`favorite_all` or `preferred_only` with configured sites), confirm a preview within 15 minutes, and follow the background run. A stale preview returns HTTP 409 |
| `GET /tagging` | Device-only enable state, availability, model size, download/file progress and recovery error |
| `PUT /tagging` | `{ "enabled": true/false }`; enable the model download and backfill, or stop while keeping completed tags |
| `GET/PUT /originals` | This device's **Sync pictures and videos** choices: `{ "upload", "keepAll" }`, where PUT changes the ones it receives. GET adds `defaultKeepAll`, `folderConnected`, `localBytes` and the worker's `status` (`{}` until its first pass). A PUT also retries the originals that could not be fetched |
| `GET /originals/preview?keepAll=` | What that choice would change: `download`, `free` (at most) and `staying` (favorites whose post is gone), each `{ files, bytes }` |
| `GET/PUT /files/{id}/keep` | `{ kept, locationType }`; PUT `{ "kept": true/false }` keeps the original on this device, downloading it if missing, or lets the setting decide again |
| `POST /files/{id}/release` | The detail view closed: an original that opening it downloaded leaves this device again, unless it is kept or the device keeps every file. HTTP 204 |
| `GET /trash`, `POST /trash/{sha}/restore`, `POST /trash/empty` | `{ files, days }`, each file with `trashedAt` and `purgeAt`; restore one, or delete all for good. HTTP 400 when the file to restore is already gone |
| `GET/PUT /trash/settings` | `{ "enabled": true/false }`; GET adds `days` |

Invalid setting bodies and queries return HTTP 400. Storage failures return HTTP 500
with disk-space and permissions guidance. Features not yet implemented
return HTTP 501 instead of reporting success. Setting updates are atomic.
Saved settings are validated on read; corrupt values are reported rather
than replaced silently. Request bodies are limited to 64 KiB, except uploads and
`POST /explore/copies` (8 MiB: its 5,100 posts take about 2 MB).

## Tag vocabulary and search

The first tag starts the public vocabulary import in the background. Later
imports run when the saved vocabulary is at least seven days old. The app shows
no vocabulary setting. After a failed import the next attempt waits 5 minutes,
then 15 minutes, 1 hour, 6 hours and then a day for each further failure in a
row; a successful import resets the count. Opening the app does not skip the
wait: iOS restarts the core each time the app opens. Each failure
writes a `[developer]` line with the count and the next wait to the log on
Settings → Report issue. Closing the app
cancels downloads; an interrupted import is retried on the next start.

The core streams the e621 gzip CSV exports to temporary files, builds a
separate SQLite vocabulary, and reads Danbooru aliases and implications with
cursor pagination. e621 alias names take precedence over conflicting Danbooru
rows; existing custom aliases survive. It computes all implication ancestors,
including chains across sites. Category data comes from e621, then from
Danbooru for uncategorised provider tags the export does not know. Danbooru
receives those tag names; no media is uploaded. Manual categories are preserved.

Only a complete, validated import replaces aliases, implications and categories
in one transaction, together with canonical file tags and the import timestamp.
Network or storage failures retain the previous vocabulary. Search works on
stored tag names before the first download and works offline after it.

A search term and a stored tag resolve through the same aliases. Required terms
and alternatives use indexed tag joins; exclusions also honour implications
and suppressed tags. The frontend adds the enabled gallery blacklist as
negative terms and leaves explicitly searched blacklist terms visible. Query
values are SQL parameters; malformed score terms are ignored. Imported vocabulary has a one-million-row limit per Danbooru relation
table, downloads a 256 MiB compressed limit per export, and decompressed CSV
a 1 GiB limit. An oversized or malformed source fails the refresh.

## Automatic tagging

Settings → Extra shows the download (388,733,784 bytes on Linux, 194,991,463 on the iPhone) before enabling WD14.
It is off by default. The model and vocabulary come from
`SmilingWolf/wd-v1-4-convnextv2-tagger-v2`, revision
`dbd4dbe553ee51feb3bc745b614fb762080e3912`; both sizes and SHA-256 hashes
are verified before loading. Downloads stream into temporary files and
replace cached files only after verification. Closing the app or stopping
tagging removes incomplete downloads. Finished downloads are reused.

The first Linux x86-64 build fetches Microsoft's ONNX Runtime 1.30 NuGet
package (`Microsoft.ML.OnnxRuntime`) from nuget.org, checks the package and
library hashes and embeds the Linux library and license notices. It unpacks
the bundled runtime when tagging is enabled. No Python service or separate runtime installation is needed.
The published Rust binding uses its API-30 feature with this runtime;
ONNX Runtime 1.31 changes scores on the reference images. Building needs the
157.2 MB package; a user consents to the separate 388.7 MB weights in Extra.

Files are prepared with EXIF rotation and fit within 2048 pixels. WD14 resizes
them to 448×448, with horizontal-first bicubic filtering and an 8-bit
intermediate matching Pillow, then reads BGR float32 pixels. General tags
use a 0.35 threshold; the other Python categories use 0.5. Tag sorting and
the Python service's category mapping are preserved. Video tagging uses a
frame at one second, separate from image-search previews.

One model and one file run at a time. Inference runs outside the HTTP worker.
The model loads when a file waits for tags and is released after a minute
with nothing to tag, so an idle app does not hold its memory.
Stop cancels downloads immediately; in-flight CPU work finishes without
saving its result. Completed tags and results remain. An unreadable file
shows an error and does not block the remaining files; turn tagging off and
on to retry. Videos of a format the device cannot open
(`media::unreadable_extensions`; WebM, MKV, AVI, WMV and FLV on iPhone) are not
failures: they are left out of the counts and wait until sync brings results
from a device that can open them. The same list tells the Library, as
`unreadable`, which videos get no preview from their own frames.
After 100 file failures the job stops. Restarting resumes an
enabled job and skips completed files. New files enter after the library scan.

`wd14_results` stores results, including empty results, by file SHA-256 and
model revision, with a change time. Copies reuse that result without another
inference. `wd14_applied` records which local file has received it and is not
portable. Manual tags, other source tags and suppressions are preserved.
The future sync protocol transfers `wd14_results`; it never transfers the
device-only `meta` enable flag, runtime, model cache or local applied rows.
Extra controls WD14. Only booru sites appear as preferred sites in File sources.
The iPhone runs the same model through Core ML in 32-bit floats on the CPU, supplied by
the shell (`wd14_inference`) and downloaded as a 389.0 MB GitHub release asset.
Windows and other desktop targets do not have a supported tagging runtime yet.

## Verification

```sh
cargo test --locked -p gooncave-core
cargo test --locked -p gooncave-core wd14::tests::matches_python_reference_images -- --ignored
npm --prefix frontend test -- src/api.test.ts
npm run test:e2e
npm run test:desktop
```

Core integration tests use temporary SQLite databases and loopback ports.
They verify restart persistence, migrations, validation, origin checks,
media ranges, scans, thumbnails, stars, deletion, uploads, read marks, tags,
alias search, suggestions and atomic vocabulary replacement;
they need FFmpeg. Browser tests launch the Rust core with a temporary
database and a library folder holding a picture and a video. They verify
startup, saved settings, visible recovery, and opening, starring and deleting
library files.
The separate WD14 integration test explicitly downloads the pinned model
and compares three neutral images with the Python 1.30 reference: identical
tag names/categories and score differences at most 0.001. CI runs it as part
of the Rust core gate. Pixel fixtures test Pillow bicubic compatibility
without downloading model weights.

CI also builds the desktop shell with the React assets. A successful
compilation is not a substitute for testing the native window on Linux.

`tests/fixtures/core-search-reference.json` holds the expected search results
for a synthetic library. The core integration suite reads it.

## Flatpak

`desktop/flatpak/app.gooncave.desktop.yml` is the Flatpak manifest. It builds
the core inside the GNOME 51 SDK with the Rust SDK extension, adds the Electron
release and zypak, which runs Chromium's sandbox inside Flatpak's, and sets
the sandbox permissions. The
application has network access for public tag vocabulary downloads, booru
searches and media. The HTTP listener still binds only to loopback. Its
host-filesystem access is `xdg-pictures/gooncave:create`, the library folder
of earlier versions, which the first start moves into the data directory, and
`xdg-download`, where downloads such as backup exports are saved.

CI checks that the app builds on every pull request that touches the core or the
desktop shell. Only the `Weekly release` workflow makes the `.flatpak` file, which
it attaches to the release ([versioning](versioning.md)). To build and install it on this computer, install
Flatpak Builder once:

```sh
flatpak install --user flathub org.flatpak.Builder
```

Then, from the repository root, close GoonCave and run:

```sh
npm --prefix frontend run build
flatpak run org.flatpak.Builder --user --install --install-deps-from=flathub --force-clean flatpak-build desktop/flatpak/app.gooncave.desktop.yml
```

The first build downloads the GNOME 51 SDK and the Rust extension, about
3 GB. `flatpak-build/` and `.flatpak-builder/` hold the build and its cache.
`~/.cache/gooncave-flatpak-cargo/` keeps compiled Rust dependencies, so later builds
are faster. Delete it to free the space; the next build recreates it.

## Explore engines

When an Explore search is cancelled, the frontend stops the slow-site and
timeout timers for each request immediately. A provider that ignores the
abort signal cannot report a slow site to the next search.

FurAffinity provides New without tag search. Shimmie provides New; unsupported
Hot and Score options are excluded. Moebooru and Szurubooru approximate Hot with
score in the last day. Gelbooru approximates bounded score periods with an ID
range derived from measured upload times; a failed measurement produces a site
error instead of silently searching all time. Live provider checks, including
the accuracy of these approximations, remain in issue #288.

Philomena uses its Wilson score within the current and previous UTC day for
Hot, and score within the selected calendar period for Popular. Moebooru
requests tag categories together with posts in its version-2 API. Older
instances can still return their original post array with general tags.
Philomena's artist and character namespaces retain their groups; tags without
a recognized namespace remain general.

Votes need a username and API key in Accounts. A repeated up/down request sets
the same direction; the interface's second click deliberately removes that
vote. Danbooru removal looks up the authenticated account and deletes only its
vote record. e621 removal uses its explicit delete operation instead of
toggling a possibly stale vote. Szurubooru sets the desired score directly. Mutations
are never retried automatically after an interrupted response.

A Cloudflare browser check (`cf-mitigated: challenge`) or HTTP 429 means the
site did not run the request, and Cloudflare checks only some requests. Every
booru read and write that meets a check is sent again after 2, 5 and 12 seconds;
a 429 is not, because the site then pauses (below). A refusal that outlasts these
answers HTTP 502 with `code` `BOORU_CAPTCHA` or `BOORU_RATE_LIMITED` next to
`error`. Explore then sends a favorite again for about eight minutes after a
`BOORU_RATE_LIMITED`, and shows a `BOORU_CAPTCHA` at once: only a browser passes it.

The SQLite database is private to the device owner on Unix. API keys and session
cookies are never returned by the site endpoints or copied into media links.
The media signing key lives in device-only `meta`. Outbound reads validate and
pin public DNS addresses; redirects to another origin are refused. Previews and
samples of every site go through the core's signed `/explore/media` links, so
the cache keeps them; FurAffinity's files go through them too, because its
Cloudflare refuses a burst of requests. Other sites' files stream from their CDN. Explore also signs `colorSourceUrl`
(a page can read the pixels only of same-origin pictures) and `matchPreviewUrl`
(read by gallery matching and by the comparison of copies). Media requests through the core carry the
provider's referrer without account credentials. A site that answers 429 is
asked nothing for 5 seconds, doubled for each 429 in a row up to 5 minutes and
never shorter than its `Retry-After`: requests to it fail at once with
`BOORU_RATE_LIMITED` until then, and its next success ends the pause. A success
to a request sent before the 429 does not. Provider failures
include recovery guidance without echoing remote response bodies or secrets.

Engine tests use local HTTP fixtures with fake credentials; their loopback
exception is compiled only in unit tests. The browser tests reach a fake booru on
127.0.0.1 because `playwright.config.ts` starts the core with
`GOONCAVE_TEST_LOCAL_SITES=1`; without it, a site on this computer is refused. Run the focused checks with:

```sh
cargo test --locked -p gooncave-core --test boorus
cargo test --locked -p gooncave-core --lib booru
cargo test --locked -p gooncave-core --lib explore::tests
```

## Favorites

Accounts → Sync favorites imports files into the active library root. Gelbooru
and Rule34 need a numeric user ID and API key to import, plus a session cookie
to add or remove favorites. An add answered with a server error is sent again
after 0.5 and 1.5 seconds; the new favorite is then looked for on the first
page of the favorites list, which Rule34 can update a moment late. A removal
is confirmed by the favorites page the site answers with; the sign-in page
there means the session has ended. Neither reads the whole list. An e621 or
Danbooru add refused as a duplicate is checked with one `fav:` search.
FurAffinity needs a username and session cookie.
Szurubooru uses its token-authenticated favorites API. Other engines do not
advertise favorites support. Sites without saved account
credentials are skipped by the default import so they can still be used for browsing.

Downloads are streamed to temporary files and published only after their media
content is validated. A download stops when the site sends more than 10% over
the size it gives for the file, or when the library disk falls under 1 GiB free
(checked at the start and every 64 MiB); there is no fixed size limit. While it
downloads, the file is named `.favorite-…` with its extension, and the library
scan leaves it out; the scan removes one not written for an hour, which a stopped
download left behind. A download ends after 25
seconds without data, so a slow one goes on while data keeps coming, for up to
6 hours. API requests, writes and Explore's media still end after 25 seconds
in all. Other favorite changes do not wait for a download: when it ends, the
core takes the favorites lock and checks that the post still is a favorite
before it saves the file. Lists are read in
pages, with at most 1,000 pages per site. Repeated pages or cursors stop the
import with a recovery message. Already imported files are skipped when they
still exist; missing copies are downloaded again. FurAffinity page requests are
spaced at least one second apart. Its image hosts are not spaced: Explore loads
at most four previews at a time, retries one its CDN refuses, and lets the
webview keep every signed preview, so a grid seen before loads without asking
the booru again.

FurAffinity and Rule34 put a Cloudflare browser check in front of their pages,
which only a browser engine passes. The desktop and iPhone apps register their
browser engine with the core (Electron's on the desktop, WebKit on iPhone): requests to `www.furaffinity.net` and `rule34.xxx`
run as `fetch()` calls inside a hidden page of that site, with the saved
session cookies (`a` and `b`, or `user_id` and `pass_hash`) added to its cookie
store, and a window shows the check when Cloudflare asks the person to complete
one; on the iPhone the page's `cf-mitigated: challenge` header marks it in any language. FurAffinity's picture hosts (`t.`, `d.`, `a.furaffinity.net`) show the same check: the core downloads their files directly first and, when the host refuses with anything but a missing file or a fault of its own, fetches them the same way, from a hidden page of the file's own host, as base64. A fault (5xx) is asked again once after 2 seconds, and a host that does not answer in time is not asked again: a browser gets the same answers, and its requests run one at a time with the site's pages. When the iPhone's hidden page is refused too, other than by a fault, it opens the picture itself as a page and reads it from there. These pages are spaced at least one second apart. A load or `fetch()` of the hidden page that gets no answer in 25 seconds ends as unreachable and the hidden page starts over, so the requests queued behind it go on; the wait while the person completes a check has no limit. The hidden page loads no
pictures, fonts or other sites' scripts, except Cloudflare's check. The desktop
engine keeps its cookies in Electron's `persist:browser` session, and closes the
hidden page, with its page process, after a minute without requests or when it
moves to another site; the next request opens it again. `api.rule34.xxx`, images
and every other site still use the core's own client. Without the apps, those
pages use that client too and fail while the check is on. Accounts → Sign in to
FurAffinity or Sign in to Rule34 opens a sign-in window. It first drops the
session GoonCave's browser holds for that site, so only a new sign-in counts and
the window stays open until the person signs in. The Accounts check counts
Rule34's account page as signed in when it offers to log out, by a link or a form.
The session cookie is
the manual fallback, and line breaks pasted into it are removed.

Imported files retain the post tags and original source link. Explore uses the
remote favorite state when supplied by the site, and otherwise checks the local
favorites records. File deletion removes the remote favorite first when the
site's reverse-sync setting is enabled; a refused remote action preserves the
local file. Unfavoriting removes only the managed copy, retaining shared copies
and files moved elsewhere. The removed copy is deleted for good on every
device, without the trash.

Adding or removing a favorite during sync takes precedence over a previously
read remote page. Cancel sync keeps completed imports. Closing the app cancels the import and
cleans unfinished temporary downloads. Run Sync favorites again to continue;
existing copies are skipped. The Library's Sync favorites button starts the
same sync as Accounts.

Sites with Automatic sync on sync while the core runs: a full sync 30 seconds
after start and then every 24 hours, and a short sync every 15 minutes. A short
sync stops at the first favorites page whose posts are all in the library, so
it costs one request per site when nothing is new. Both times follow the wall
clock, so a device that slept runs the missed sync once on wake. A run is
skipped while another favorites sync is running. The setting is still stored
as `site_auto_sync_midnight` and synced as `siteAutoSyncMidnight`. Credentials stay in the device-only database
and are never sent to media hosts. Live account checks remain separate from the
fixture tests; they require the owner's account and permission for remote writes.

A full sync also notes the saved favorites the site no longer offers in
`missing_favorites`, and when it read the whole list in `favorite_listings`.
A device that does not keep every file keeps the files of those favorites
([ADR 0013](../adr/0013-keep-files-of-deleted-posts.md)). Gelbooru engines leave
deleted posts out of a page of favorites, so a page with fewer than 50 posts is
the last only when it has no link to a next one.

## File sources

Settings → File sources → Find sources automatically starts or pauses searches.
The retry schedule appears below Automatic search. In Preferred sites, tap one
or more site icons to choose what ends a search. Any site clears the selection
and dims the site buttons, which remain selectable. Any site accepts the first matching
post with tags and a source URL from an enabled site. Selecting sites keeps tags
from other matches but continues until one preferred site matches or retries run
out. If all preferred sites are unavailable, enable one in Accounts or choose Any
site. The Sources window shows qualifying matches from every site, even when
an earlier version hid them. The settings page lists enabled sites alphabetically
without counting tagged files per site.

The `automatic` flag is independent of `targets`, the list of preferred sites.
An absent flag preserves the old opt-in rule. Empty legacy targets leave search
off. Search sends a small PNG preview to Fluffle and,
when an API key is saved, SauceNAO. The key is never included in URLs or
diagnostics, and providers receive no local paths. Requests are serialized and
cancelled when the core closes.

Automatic search runs a round each second: one search with each provider that
is not paused, on the first file of its queue, and a check every 10 seconds
when nothing is due (ADR 0009). Each provider's queue holds files in their first
week, newest first, then files searched again. SauceNAO searches a file only
after Fluffle has, so its quota goes to files Fluffle could not match. Each
provider searches a file daily for a week, then 1, 2 and 4 weeks after its last
search and once more 90 days later ([ADR 0016](../adr/0016-file-source-retries.md)).
SauceNAO searches files again only while more than 20 searches of its day
are left. A file stops when all available providers have finished.
`POST /sources/search-again` requests one more round for just those stopped
files, even while automatic search is paused. It preserves the retry history
and leaves pending files on their original schedule. Manual searches remain
available. The first search of a video uses its first frame, later ones an
interior frame. SauceNAO answers say how many searches are left: with none left
in its 30-second window automatic SauceNAO searches wait 30 seconds, with none
left in the day an hour. A refusal for a request limit pauses the same way; a
provider that cannot be reached or is offline pauses for 30 seconds. Neither
search counts. A count of searches left older than a day is ignored. Pauses are saved and survive a restart. The
scheduler, the Sources window, the counts in Settings and the iPhone background
window share these rules (`source_jobs::schedule::queue`).
`GET /files/{id}/providers` also returns `nextSearch`: when the next automatic
search of the file is due, or why none is planned; with `?ahead=true`, a file
due now also gets how many files its provider searches first, which the detail
view asks for only with Debug info on. The `stopped` state means no attempts
remain. `GET /sources` counts local files with an accepted match (`matched`),
those that have stopped (`failed`), the rest (`pending`) and those due now
(`queued`). A paused file can be pending without being queued.
`PUT /sources/settings` answers with the saved settings only; the screen reads
the counts again afterwards.
SauceNAO matches require at least 90% similarity; Fluffle accepts exact matches
because its distance is relative to the other returned candidates. Before its
tags are copied, a still picture without see-through parts is compared with the
post's preview: a post of the file's shape that looks different shows another
picture, and its match is removed. A post of another shape is taken for another
crop or edit of the same picture, whose tags still apply. Each app run also copies tags once
from saved Fluffle matches that have given none yet. The most confident trusted
match per configured site supplies its tags. Failed searches
retain the last successful results. Removing a match removes its source tags
and refreshes remaining candidates. Manual tags and suppressed tags are preserved.

Refreshing tags keeps completed updates when another site fails and reports the
failure so it can be retried.

After a search, the best trusted match on a site with Auto-favorite source
matches on is favorited on that site. The favorite record points at the
library file, so the next favorites sync skips the download. A post already
recorded for that file is not favorited again.

A post the person unfavorited, directly or by deleting its file or through the
duplicate policy, is saved in `favorite_choices` as `removed`. Automatic
favoriting, Explore's "Favorite every matched copy" and the duplicate policy do
not favorite it again. Posts the policy removed with `preferred_only` are not
added back after switching to `favorite_all` either. A favorite made by the
person in GoonCave changes the row to `favorite`. One made on the site changes
it to `refavorited` once a favorites sync lists the post: the policy treats it
as a favorite, automatic favoriting still leaves it alone. The rows sync, and
the latest choice wins (see [sync.md](sync.md) and
[ADR 0007](../adr/0007-synced-favorite-choices.md)).

When the downloaded file of a removed favorite cannot be deleted, the link
between them stays, so removing the favorite again deletes the file. Until
then the post counts as removed, and the duplicate policy leaves that file out
of its groups: it neither keeps it in place of the copies nor deletes it.

Accounts → Re-fetch tags reads again, one post every 1.5 seconds, each file
tagged from that site whose tags have no categories. Nothing is removed first,
and an answer without categories keeps the stored tags. A post that fails is
counted and the run continues; Stop keeps completed updates. A disabled site is refused
with HTTP 400, so it receives no requests. Tests use neutral media, fake keys and loopback
provider fixtures; they do not verify live-provider accounts or quotas.

## Cache of site answers

The core keeps what it loaded from the sites in `<data>/cache`, or on the
iPhone in a folder of `Library/Caches`, which iOS may empty when space runs low and leaves
out of backups. One file per entry, listed in `cache_entries` with its size, type and the times it was
fetched and last used. `cache_usage` holds the total, kept by triggers.
Library thumbnails and originals are not part of it. An entry whose file is gone reads as nothing
kept.

| Data | Kept for | When the site is asked again |
| --- | --- | --- |
| Previews, samples and GIF previews (`/explore/media`) | Until evicted | Never: a signed link names one file |
| Single post (opened by link, pool pages, library detail) | Until evicted | Every time, because it says whether you favorited or voted it; the copy answers only when the site does not |
| Tags, description, related posts and pools (Explore and library detail) | Until evicted | In the background once the copy is a day old; the new answer is shown next time. A post the site removed is forgotten |
| Comments | Until evicted | In the background once the copy is an hour old |
| Explore search pages and pool pages | Until evicted | Always; the copy answers only when the site cannot be reached |

A post the site removed is not answered from the cache. Settings → Extra
limits the cache to 1, 3 (default), 5 or 10 GB, or leaves it unlimited
(`extra.cacheLimitGb`, 0 for unlimited; it stays on the device). After every
write, at start and when the limit changes, a cache over its limit removes
the entries used least recently until it holds 90% of the limit. An entry's
file is written before its row and removed before it, so a crash leaves at
most a row without a file, which the next read forgets.

Without a network the app still asks the core for Explore, Subscriptions and
Pools: every site fails, so the core answers each request from the cache when
it holds a copy. A page with nothing kept asks to reconnect.

Opening a post in Explore also asks for the tags, description and related
posts of the previous and next post. Pictures from the core are sent without
a cache header, so the webview does not keep a second copy.

```sh
cargo test --locked -p gooncave-core --lib cache
```

## Subscriptions

Settings → Subscriptions stores searches on this device and mirrors each enabled
FurAffinity account's watchlist, read to its last page: an artist missing from
it counts as unwatched, so a page that cannot be read fails the sync. Follow
and Unfollow change that remote account;
they require a username and session cookie in Accounts. Other sites follow
artist tags through saved searches. Search operators and compound searches stay one query; simple
tags are batched with OR on e621 (up to 40), Rule34 (up to 20) and Danbooru (up to two).
Other sites, Gelbooru included, search one tag at a time. On Danbooru the feed
first asks which plain tags have posts or are aliases there (one lookup per 100
tags, kept a day) and skips the others, so artists followed
for other sites cost no Danbooru request; a tag that gets its first post joins
within a day.
A followed pool adds the search `pool:ID` on its own site only, sent alone.
Followed pools stay on this device: each device gives a synced site its own ID.

The feed is saved on this device, not synced and not in backups (ADR 0005). A
sync reads each search newest first until it reaches the newest post it saved
before, with no limit per search or per site, eight searches at a time: four at
once on Danbooru, two on every other site. It runs when the app starts, every
15 minutes, and in the background once the feed's first page is ready; a search
synced in the last five minutes is skipped. A first page the saved posts do not
fill waits for that sync before it reads older posts, so new posts come first.
Each run moves a site's usual search time, kept on this device, a fifth of the
way towards the middle time of its searches; the feed says a site, or the
connection when every site is, answers slower than usual. A run the iPhone froze
in the background measures the freeze, so it neither warns nor moves the usual
time. The first sync of a search, after installing or after
following it, reads one page. Adding a search keeps
the posts saved before; removing one, or changing the site's address or engine,
deletes the site's saved posts and reads it again from its newest posts, because
a saved post does not record which search found it. Posts older than 365 days
are deleted.

The feed lists the saved posts by date. A search that may have older posts sets
a limit: the list stops at its oldest saved post and the feed reads that
search's next page, for at most eight seconds per feed page, so a post read
later never lands among posts already shown. e621, Danbooru and Gelbooru page by
post ID (`page=b<id>`, `id:<N`), so posts added on top do not shift the pages
below; other sites page by number and skip the posts already read. Unread only
is a database filter. Posts a sync saves while the feed is open are counted
above it and shown on request. A site that fails is reported and leaves the
feed until it is reloaded. A sync first syncs the FurAffinity watchlists; the
one every 15 minutes leaves out sites only GoonCave's browser can load. Search
paging stops at 1,000 pages with recovery guidance. Rule34 and other Gelbooru
forks send no upload time in JSON, only the time of the last edit, and
FurAffinity's inbox only the time in each thumbnail's name, which changes when
the file is replaced. So a post never shows a date later than the post above it
from the same search; a post read again keeps the date it was saved with.

The Subscriptions page always opens at the newest posts. Show more reads up to
three feed pages; while it has found no post to show, as with Unread only past
posts already read, it reads on until it finds one, the feed ends or the page
is left. While it is open, the page asks every 30 seconds how many
newer posts were saved and offers to show them. List restoration within an open
app retains the existing scroll position and cards. Favoriting a post updates
its saved copy. Settings filters searches by the sites where the feed has saved
a match; this record stays on the device.

```sh
cargo test --locked -p gooncave-core --test subscriptions
cargo test --locked -p gooncave-core --lib subscription
```

These checks use fake credentials and loopback sites. They cover saved searches,
search batching, the date order across searches, paging past the first page,
new posts waiting above an open feed, Unread only, site errors and confirmed
FurAffinity follow/unfollow. Live account
verification remains separate; the tests do not change real remote watchlists.

## Optional daily statistics

See [ADR 0017](../adr/0017-daily-activity.md). GET `/device` returns the installation choice as `user.statistics` (null until answered). PUT `/activity` saves a boolean locally. Every window reads this choice on return. The core checks it again before sending. The foreground app waits for pending iPhone lock checks and posts JSON
`true` to the local `POST /activity` after consent. Debug builds, automated
browsers and builds without an endpoint do not send remote reports. The core
waits for the initial sync when connected, skips an unchanged successful
report and limits the outgoing request to eight seconds without redirects.
A pending report gets two retries a minute apart while visible to allow
initial sync to finish. Visible sessions start a new report at UTC midnight. A pending report during the first five minutes waits until at least 00:06 UTC for cleanup before retrying. Returning to the foreground or reconnecting tries
again. No backlog of offline days is sent. The Worker returns 503 while any earlier day awaits cleanup. Check scheduled job failures and D1 quotas if this persists beyond the hourly run.

### Operator setup

The dedicated gooncave-activity Worker uses the DB binding in
`activity/wrangler.jsonc`. From `activity/`, check the personal account
with `npx wrangler whoami` before using `npx wrangler deploy`. The deployed
endpoint is `https://gooncave-activity.imagesearch.workers.dev/activity`.
For another app reuse worker.mjs and schema.sql with a separate configuration,
Worker name, schedule and database. Never reuse GoonCave's database ID.
Verify scheduled cleanup and rate limits before enabling client reporting.

After privacy approval, set the repository variable
GOONCAVE_ACTIVITY_URL to the deployed HTTPS URL ending in /activity for future
Flatpak and iPhone builds. Leaving it unset disables delivery. Disable the route
to stop previously distributed clients. Review delivery and consent separately
for [Android and Windows 3.0](release-3.0.md).

In the private D1 console run:

```sql
SELECT * FROM daily ORDER BY day DESC LIMIT 30;
```

Each linked group and each unlinked installation counts once in estimated_users.
Installations counts distinct installation codes. Multiple_installations counts
groups with two or more codes. Unlinked counts reports without a group.
A missing day means no reports were recorded. Reinstalls and separate libraries
can inflate estimates. Shared libraries and opt-outs can lower them. Devices
may report different groups until sync converges. Test aggregation and cleanup
with `node --test activity/worker.test.mjs` on Node 24.
