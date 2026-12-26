# Feature inventory

This is the list of features the Rust core must cover on every platform:
desktop and iPhone. A platform reaches parity when every row works on it.
The decision behind the core is
[ADR 0004](../adr/0004-flatpak-desktop-and-device-sync.md).

The source is the React routes in `frontend/src/router.tsx` and the core's
HTTP routes in `core/src/`. A feature added to the product after this list must be added
here in the same change.

## Website

[Support](../website/support.html) opens from the home and privacy pages
and from Settings → Donate in the app.
Visitors can reveal SEPA details, copy the IBAN or scan the QR code in a
compatible banking app. GitHub Sponsors accepts one-time and monthly
contributions. Contributions are optional and unlock no features.
The website collects no payment information.

## Welcome and daily statistics

Welcome uses the installed desktop icon directly, including its original margins. The desktop layout fits one full row of accent colours.
New and existing installations open Welcome until they choose Allow statistics
or No thanks and continue to Accounts or the library. Existing colours and
accounts stay in place. Changes to mode and accent apply immediately.
Hover over or tap the question mark next to Help improve GoonCave for details
on reporting and retention. The Usage statistics switch in Settings → Extra → Privacy controls future reports independently on each
device. The desktop window and external browser share one choice in the local database. Offline use and sync
work with either answer. See [daily statistics](core.md#optional-daily-statistics).

## Screens

| Area | Frontend route and code | Backend routes | Acceptance check |
| --- | --- | --- | --- |
| Contextual setup | `frontend/src/features/shell/SetupTip.tsx`, Library, Explore and the sidebar | Local preferences and existing settings reads | [Setup hints](styles.md#setup-hints) offer actions when their prerequisites are available. |
| Library and file detail | `/app/gallery`, `frontend/src/features/library/`, `frontend/src/features/file-detail/` | `GET /files`, `GET /files/:id/content`, `DELETE /files/:id` | Browse, open a file, inspect details, delete a file, and return to the same place. |
| Thumbnails | `frontend/src/features/library/` | `GET /thumbnails/*` | Every image and video in the library shows a thumbnail in the grid. |
| File tags | `frontend/src/features/file-detail/` | `GET /files/:id/tags`, `DELETE /files/:id/tags`, `POST /files/:id/tags/manual`, `POST /files/:id/tags/suppress`, `POST /files/:id/tags/refresh`, `GET /files/:id/tags/refresh/:jobId` | Add and remove a tag by hand, refresh tags from the boorus, and see the result. |
| Library stars | `frontend/src/features/file-detail/` | `POST /files/:id/star` | Give a file a star once per day and sort the Library by stars. |
| File sources | `frontend/src/features/file-detail/` | `GET /files/:id/providers`, `POST /files/:id/providers/:provider`, `POST /files/:id/matches/remove`, `GET /files/:id/source-text` | Run SauceNAO or Fluffle on a file, see the matches, and remove a wrong match. |
| Parent/child posts and pools | `/app/pool`, `frontend/src/features/pools/` | `GET /files/:id/relations`, `GET /files/:id/pools`, `GET /explore/post-relations`, `GET /explore/post-pools`, `GET /explore/pool` | Open a related post or a pool, step through it, and return to the starting result. A related post or pool post already saved opens in the Library, and pool tiles show it as saved. |
| Explore | `/app/explore`, `frontend/src/features/explore/` | `GET /explore/posts`, `GET /explore/post`, `GET /explore/post-tags`, `GET /explore/post-text`, `GET /explore/post-comments`, `POST /explore/gallery-matches`, `GET /explore/totals` | Search configured sites and see how many posts the search finds, summed over its sites, with `+` when a site gives no total (Subscriptions shows no count); open posts, and load more without moving shown posts. Cancelled searches stop reporting slow sites. Posts already in the library are marked. An open post lists its comments after its tags, on sites that publish them. A library file lists the comments of the post it was saved from (`GET /files/:id/comments`). |
| Explore actions | `frontend/src/features/explore/` | `POST /explore/vote`, `POST /explore/favorite`, `POST /explore/unfavorite` | Vote on a post and add or remove a booru favorite where the engine supports it. |
| Booru previews and cache | `frontend/src/features/explore/`, `frontend/src/features/settings/ExtraSettings.tsx` | `GET /explore/media`, `GET /cache` | Previews, post details and search pages already loaded open from the cache on this device; Settings → Extra limits its size and the entries used least recently go first. |
| Recent searches | `frontend/src/features/explore/recentSearches.ts` | `GET/PUT /settings/explore` | An empty Explore search box offers the last 20 searches, shared between devices. |
| Subscriptions feed | `/app/explore?feed=subscribed`, `frontend/src/features/explore/` | `GET /explore/subscriptions` | Browse the feed of followed artists and tags, saved on the device and synced in the background. |
| Read marks and History | `/app/explore?feed=history`, `frontend/src/features/read-marks/`, `frontend/src/features/explore/` | `POST /read-marks`, `DELETE /read-marks`, `GET /read-marks/history`, `POST /read-marks/history/remove` | Mark files and posts as read while scrolling or opening them; the Unread only filter hides them, and the History page lists the read posts and the files opened in the Library, newest first. History filters by site, by tag (posts read before tags were kept have none) and by period. Removing entries makes them unread again. Turning History off in Extra deletes them. |
| Multiple selection | `frontend/src/features/selection/` | Existing file, star, favorite, vote and History endpoints, one request per item except History removal | A long press on a tile, or Ctrl/Cmd/Shift-click, selects it in Library, Explore, Subscriptions and History; taps add or remove tiles. The bar applies one action to all of them (Library: give a star, add or remove tags, delete; Explore and feeds: favorite, unfavorite, vote up or down; History: remove only), confirms destructive ones once, and reports failures with Retry failed. The bar sits at the bottom right on the row of the corner buttons, which hide while it is open; when its buttons do not fit, as on a phone, they open from an Actions menu above the bar. Escape or Cancel leaves. |
| Offline mode | `frontend/src/lib/online.ts`, `frontend/src/features/shell/OfflineChip.tsx`, `frontend/src/features/shell/OfflineNotice.tsx` | `GET /files?location=LOCAL` | Without a network the page heading says Offline and the Library shows only downloaded files. History marks library files that cannot open. Explore, Subscriptions and Pools show what the cache kept and open its posts; a picture never loaded says it loads on reconnecting, and a page with nothing kept asks to reconnect. |
| Tag search and autocomplete | `frontend/src/features/library/` | `GET /tags/suggest` | Search with booru syntax (`a b`, `~a ~b`, `-a`, `score:>5`) and get suggestions from the library's tags. |
| Games tab | `/app/games`, `frontend/src/features/games/` | None | Show the existing placeholder; no game is implemented. |

## Settings

| Area | Frontend route and code | Backend routes | Acceptance check |
| --- | --- | --- | --- |
| Booru accounts | `/app/settings/accounts`, `/app/settings/accounts/add`, `/app/settings/accounts/add/:choice`, `/app/settings/accounts/:siteId`, `frontend/src/features/booru-sites/`, `frontend/src/features/favorites-accounts/` | `GET /booru-sites`, `GET /booru-sites/engines`, `POST /booru-sites`, `POST /booru-sites/detect`, `PUT /booru-sites/:id`, `DELETE /booru-sites/:id`, `POST /booru-sites/:id/test`, `GET /credentials`, `PUT /credentials` | Accounts lists each site A to Z, two per line when the page has room, with three chips, Read, Favorites and Login (only those the site has), each works, needs setup, failed or not checked, and the first problem in words. Add site opens its own page: a field for any address, then the suggested sites not added yet as rows with what each can do. A suggested site shows what it gives and the credentials its favorites need, then Add (FurAffinity signs in at once where the app can). The address field finds the engine as it is typed, and the site is named after its host, with the site's own logo, or lets the person pick the engine when it is not recognized. No credentials are asked there: the site's page opens next. A new site starts with Automatic sync and Auto-favorite source matches on. A site's page checks the site once on opening and puts the fix beside each line that does not work: Open the key page (Gelbooru engine), Sign in, Enter credentials or Check again; when everything works the lines fold into one and the saved credentials show as text with Change (FurAffinity, where the app opens its sign-in window, shows Sign in or Sign in again instead, with no form). Then the options, Re-fetch tags and Delete site. Suggested providers end with an always visible [Supported features table](styles.md#provider-support) showing what GoonCave supports independently of the current credentials. The list shows what each site last answered: GoonCave keeps it from Explore searches, favorite changes and these checks, so it stays after a restart without asking the sites again. A site with no answer yet (just added, or with new credentials) is checked once when Accounts lists it, and its row says Checking… meanwhile. Works from 375 px wide. |
| Favorites sync | `frontend/src/features/favorites-accounts/` | `GET /favorites/settings`, `PUT /favorites/settings`, `POST /favorites/sync`, `GET /favorites/sync/status`, `POST /favorites/sync/cancel` | Sync booru favorites both ways, follow its progress, and cancel it. A full sync also notes the favorites the site no longer offers, whose files stay on a device that does not keep every file. Errors under the progress are only those a later sync can fix; a favorite no sync can save (deleted, without a file, or not a picture or a video) goes to the log on Settings → Report issue. |
| Tag refresh per site | `frontend/src/features/booru-sites/` | `POST /booru-sites/:id/tags/refresh`, `GET /booru-sites/tags/refresh`, `POST /booru-sites/tags/refresh/cancel` | Refresh the tags of every file from one site, follow its progress, and cancel it. |
| Library folder and imported files | `/app/gallery`, `frontend/src/features/folders/` | `GET /folders`, `POST /folders/:id/uploads` | Put files in the single library folder or its subfolders, or drop or paste them into the app, share them to GoonCave from another iPhone app, or pick them with "Add files" on iPhone, and see them in the gallery. Open the library folder from the gallery in the desktop app. |
| File sources settings | `/app/settings/file-sources`, `frontend/src/features/favorites-source/` | `GET /sources`, `PUT /sources/settings`, `POST /sources/search-again` | Turn automatic search on or off. Read the retry schedule. Accept any site or choose preferred sites by icon. See found, pending and stopped files. Retry stopped files once. View matches from every site in the file’s Sources window. |
| Matching images (duplicates) | `/app/settings/duplicates`, `frontend/src/features/duplicates/` | `POST /duplicates/scan/start`, `GET /duplicates/scan/status`, `POST /duplicates/scan/cancel`, `GET /duplicates/settings`, `PUT /duplicates/settings`, `POST /duplicates/policy/preview`, `POST /duplicates/policy/confirm`, `GET /duplicates/policy/status`, `POST /duplicates/policy/retry`, `GET/PUT /duplicates/thumbnails` | Choose what happens to copies (do nothing, keep every favorite, keep chosen sites only); a choice that removes favorites or deletes files asks first, with the planned counts. Retry failed actions. On a device that does not keep every file, match pictures through their thumbnails after a warning, or follow the link to Keep every file. |
| Subscriptions | `/app/settings/subscriptions`, `frontend/src/features/settings/SubscriptionsSettings.tsx` | `GET /settings/subscriptions`, `GET /settings/subscriptions/tags`, `PUT /settings/subscriptions/tags`, `POST /settings/subscriptions/tags`, `POST /settings/subscriptions/artists`, `DELETE /settings/subscriptions/artists` | One input and one list of searches, artists and pools, each marked with the logo of every site where it has results; artist names also sync with the FurAffinity watchlist; filter the list by name and site from the lens; Show as text beside Searches edits or pastes the searches one per row, also when none are followed yet; see the change in the feed. |
| Shortcuts | `/app/settings/shortcuts`, `frontend/src/features/settings/ShortcutSettings.tsx` | `GET /settings/shortcuts`, `PUT /settings/shortcuts` | Remap a shortcut and use it. Not listed in Settings on iPhone, which has no keyboard. |
| Blacklist | `/app/settings/blacklist`, `frontend/src/features/settings/BlacklistSettings.tsx` | `GET /settings/blacklist`, `PUT /settings/blacklist` | Hide tags in Explore, Subscriptions, the gallery, or any of them. Laid out like Subscriptions: add a tag or paste a list, hidden tags as pills folded after 8 rows, remove with Edit and Undo, or switch to the list as text with Show as text beside Edit (Subscriptions does the same for its searches). |
| Appearance | `/app/settings/appearance`, `frontend/src/features/settings/AppearanceSettings.tsx` | None; stored on the device | Choose mode, accent and the quick button beside each page's main corner button; the choice survives a restart. |
| Extra settings | `/app/settings/extra`, `frontend/src/features/settings/ExtraSettings.tsx` | `GET /settings/extra`, `PUT /settings/extra`, `GET /cache` | Change display preferences. Debug info, off by default, shows the counts of automatic tagging, the Keep the best quality progress and the space the cache uses. Errors that tell you what to do stay visible without it. |
| Keep the best quality | `/app/settings/extra`, `frontend/src/features/settings/BestQualityProgress.tsx` | `GET /best-quality/status`, `PUT /settings/extra` | Off by default. When a post shows a library picture, video or GIF with more pixels, or as many with less compression, the better file replaces it in place and keeps its tags, stars, marks, favorites and Library place; the old file goes to the trash. A video or a GIF is replaced only by one of its own format, with the same length, frames and sound. With Debug info also on, Extra shows the progress: state (also when videos wait for Wi-Fi on iPhone), files compared, outcomes and the latest replacements. |
| Donate and credits | Settings, `frontend/src/features/settings/SettingsMenu.tsx` | None | Open the Support page in the system browser from the centered Donate link below the settings list. The credits below it link to laskystar and e1547. |
| Report issue | `/app/settings/report`, `frontend/src/features/settings/ReportIssueSettings.tsx` | `GET /report`, `POST /report/window-error` | Read the latest log, edit it, copy it or open a prefilled GitHub issue. |
| New version | `/app/settings` and every main page, `frontend/src/features/app-update/` | `GET /update`, `GET/POST /update/install`, `POST /update/restart` | When GitHub has a newer release, a card says so in the side menu, or at the top of Library and Explore on a phone, until it is closed; What's new shows the release notes. On Linux, Update installs it with its progress and Restart opens it; on iPhone, Open releases opens the page. A failed install offers Try again and the releases page. |
| Health | None | `GET /health` | The interface can tell that the core is running. |

## Background work

These jobs run in the core without a route of their own.

| Job | Acceptance check |
| --- | --- |
| Folder watcher and periodic rescan | A file added to a folder appears in the gallery without a manual scan. |
| Favorites auto-sync | Sites with automatic sync on get new favorites within 15 minutes and a full sync at start and once a day. |
| Tag database refresh | The alias, implication and category tables are imported again each week. |
| WD14 backfill | Files without WD14 tags get them. |
| Missing source scan | Fluffle and SauceNAO search newest files first, daily for a week and then after intervals of 7, 14, 28 and 90 days. Searches stop at an accepted match or the last attempt. SauceNAO follows the quota its answers report; a pause survives a restart. With Debug info on, a file's Sources say its place in the queue. |
| Duplicate policy runs | A confirmed policy runs again when the library changes. |
| Device sync folder | Settings → Backup & sync connects Google Drive or a WebDAV folder, one at a time. |
| Device sync download | While the app is open, changes of other devices are looked for every 2 minutes, or every 10 on an iPhone on mobile data. Only the changes not read yet are downloaded. |
| Device sync upload | A change uploads to the sync folder within 2 minutes, alone in a small file; read marks alone within 10 minutes; leaving the app uploads at once. |
| Preview cache cleanup | Old and least recently viewed booru previews are removed. |
| Keep the best quality worker | With the option on, while the app is idle, posts due for a comparison are compared one a second until none is left, then again every 30 minutes; the iPhone also runs it in the long background window. The favorites sync queues favorites whose post says its file is better. A copy is downloaded only when the disk keeps 1 GiB free; on iPhone, videos and GIFs only on Wi-Fi. |

## Booru engines

The baseline is the nine engines registered in
`core/src/booru_engines.rs`: e621, Danbooru, Gelbooru,
FurAffinity, Moebooru, Philomena, Sankaku, Shimmie and Szurubooru.
Capabilities differ by engine. Compare each site's actions in the engine
code rather than assuming every engine supports every action.

## Media

The core serves media to the interface over local HTTP. Files are not
protected by a login. Video must play and seek; ADR 0004 records that video
fails through the `tauri://` protocol on the Linux Flatpak.
