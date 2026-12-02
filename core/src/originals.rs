//! Every device shows the whole library, whether or not a file's original is on it. A file this
//! device knows only from sync has a `REMOTE` row in the `Synced` folder; fetching its original
//! makes the row `LOCAL`. Deleted files wait in the trash, shared by every device, before each
//! device deletes them for good.

use crate::{
    booru_engines, booru_favorites,
    booru_http::{Transport, USER_AGENT},
    boorus,
    db::{read_setting, write_setting, Database, OWNER_ID},
    favorite_library,
    library::{self, NOW},
    media, sync,
    transfers::{self, Outcome, Transfers},
    webdav::Folder,
    Error, Result,
};
use axum::{
    extract::{Path as UrlPath, Query, State},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc, Mutex},
    time::{Duration, Instant},
};

/// The library subfolder that holds originals fetched from sync.
pub(crate) const SYNCED_DIR: &str = "Synced";
/// How long a deleted file can be restored.
pub(crate) const TRASH_DAYS: i64 = 14;

/// SQL for the time a file trashed now is deleted for good: `trashed_at` at or before it.
pub(crate) fn purge_before() -> String {
    format!("strftime('%Y-%m-%dT%H:%M:%fZ','now','-{TRASH_DAYS} days')")
}

pub(crate) fn library_root(c: &Connection) -> Result<PathBuf> {
    Ok(PathBuf::from(c.query_row(
        "SELECT library_root FROM users WHERE id = ?1",
        [OWNER_ID],
        |r| r.get::<_, String>(0),
    )?))
}

/// The `Synced` folder's row, made with the folder on first use.
pub(crate) fn synced_folder(c: &Connection) -> Result<(String, PathBuf)> {
    let directory = library_root(c)?.join(SYNCED_DIR);
    std::fs::create_dir_all(&directory)?;
    let path = directory.to_string_lossy().into_owned();
    let existing: Option<String> = c
        .query_row(
            "SELECT id FROM folders WHERE user_id = ?1 AND path = ?2",
            params![OWNER_ID, path],
            |r| r.get(0),
        )
        .optional()?;
    let id = match existing {
        Some(id) => id,
        None => {
            let id = uuid::Uuid::new_v4().to_string();
            c.execute(
                &format!("INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES (?1, ?2, ?3, 'LOCAL', {NOW}, {NOW}, 'IDLE')"),
                params![id, OWNER_ID, path],
            )?;
            id
        }
    };
    c.execute(
        "INSERT OR IGNORE INTO active_library_folders (id) VALUES (?1)",
        [&id],
    )?;
    Ok((id, directory))
}

/// Whether the file left the trash for good, so no device may show it again.
pub(crate) fn purged(c: &Connection, sha: &str) -> Result<bool> {
    Ok(c.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM trash WHERE sha256 = ?1 AND trashed_at <= {})",
            purge_before()
        ),
        [sha],
        |r| r.get(0),
    )?)
}

/// The Gallery date of a file sync record, in the form this device writes, so dates compare as
/// text. `None` for a record from a version that did not send one.
pub(crate) fn gallery_at(sha: &str, data: &Value) -> Result<Option<String>> {
    record_date(sha, data, "galleryAt")
}

/// When the content of a file sync record was last added on purpose, as [`gallery_at`].
pub(crate) fn raised_at(sha: &str, data: &Value) -> Result<Option<String>> {
    record_date(sha, data, "raisedAt")
}

fn record_date(sha: &str, data: &Value, field: &str) -> Result<Option<String>> {
    let Some(value) = data.get(field).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let invalid =
        || crate::Error::Remote(format!("The file sync record {sha} has an invalid date."));
    let text = value.as_str().ok_or_else(invalid)?;
    let parsed = time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
        .map_err(|_| invalid())?;
    Ok(Some(library::iso_millis(parsed.into())))
}

/// Adds a row for a file this device knows only from its synced metadata. Returns `false` for
/// a file deleted for good.
pub(crate) fn add_remote(c: &Connection, sha: &str, data: &Value) -> Result<bool> {
    let invalid = || crate::Error::Remote(format!("The file sync record {sha} is invalid."));
    let media_type = data["mediaType"].as_str().ok_or_else(invalid)?;
    let size = data["sizeBytes"].as_i64().ok_or_else(invalid)?;
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    if purged(c, sha)? {
        return Ok(false);
    }
    let (folder, directory) = synced_folder(c)?;
    c.execute(
        &format!(
            "INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, phash, media_type, width, height, duration_ms, thumb_path, gallery_at, raised_at, created_at, updated_at)
             VALUES (?1, ?2, 'REMOTE', ?3, ?4, {NOW}, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, ?12, {NOW}, {NOW})"
        ),
        params![
            uuid::Uuid::new_v4().to_string(),
            folder,
            directory.join(sha).to_string_lossy(),
            size,
            sha,
            data["phash"].as_str(),
            media_type,
            data["width"].as_i64(),
            data["height"].as_i64(),
            data["durationMs"].as_i64(),
            gallery_at(sha, data)?,
            raised_at(sha, data)?,
        ],
    )?;
    Ok(true)
}

/// Gives a `REMOTE` row of the same content to a file found on disk, so its tags, votes and
/// favorites stay with it. Returns the row's id.
pub(crate) fn claim_remote(
    c: &Connection,
    sha: &str,
    folder: &str,
    path: &str,
) -> Result<Option<String>> {
    let found: Option<(String, String)> = c
        .query_row(
            "SELECT id, path FROM files WHERE sha256 = ?1 AND location_type = 'REMOTE' ORDER BY created_at LIMIT 1",
            [sha],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, old)) = found else {
        return Ok(None);
    };
    c.execute(
        &format!("UPDATE files SET folder_id = ?2, path = ?3, location_type = 'LOCAL', updated_at = {NOW} WHERE id = ?1"),
        params![id, folder, path],
    )?;
    c.execute(
        "UPDATE favorite_items SET file_path = ?2 WHERE user_id = ?3 AND file_path = ?1",
        params![old, path, OWNER_ID],
    )?;
    Ok(Some(id))
}

// ---- Transfers ---------------------------------------------------------------------------

const MEDIA: &str = "GoonCave/media/";
const THUMBS: &str = "GoonCave/thumbnails/";
const SETTINGS_KEY: &str = "originals";
const TRASH_KEY: &str = "trash.enabled";
/// How often the worker looks for originals to move when nothing wakes it.
const PERIOD: Duration = Duration::from_secs(60);
/// How long a listing of the sync folder is trusted before it is read again.
const LISTING_AGE: Duration = Duration::from_secs(60);
/// A thumbnail larger than this in the sync folder is not one GoonCave wrote.
const MAX_THUMBNAIL_BYTES: u64 = 20 << 20;

/// A phone has less space: by default it keeps only the originals you open or keep by hand.
const DEFAULT_KEEP_ALL: bool = !cfg!(any(target_os = "ios", target_os = "android"));
/// An original opened this recently stays on a device that does not keep every original, so it
/// does not disappear while you look at it.
const OPEN_GRACE: Duration = Duration::from_secs(24 * 60 * 60);

struct Settings {
    upload: bool,
    keep_all: bool,
}

fn settings(c: &Connection) -> Result<Settings> {
    let saved = read_setting(c, SETTINGS_KEY, &Value::Null)?;
    Ok(Settings {
        upload: saved["upload"].as_bool().unwrap_or(false),
        keep_all: saved["keepAll"].as_bool().unwrap_or(DEFAULT_KEEP_ALL),
    })
}

/// SQL that is true for a row of `files f` this device keeps whatever the setting.
const KEPT: &str = "f.sha256 IN (SELECT sha256 FROM kept_files)";

/// What the sync folder holds, by SHA-256: the name of each original and thumbnail.
#[derive(Default)]
struct Listing {
    media: HashMap<String, String>,
    thumbs: HashMap<String, String>,
}

fn by_hash(names: Vec<String>) -> HashMap<String, String> {
    let mut found = HashMap::new();
    for name in names {
        let Some(sha) = name
            .get(..64)
            .filter(|sha| sha.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        // An upload that stopped between writing a thumbnail and deleting the one it replaces
        // leaves both; the better one wins whatever order the folder lists them in.
        let kept = found.entry(sha.to_owned()).or_insert_with(|| name.clone());
        if replaces_thumbnail(&name, Some(kept)) {
            *kept = name;
        }
    }
    found
}

#[derive(Default)]
pub(crate) struct Job {
    listing: Mutex<Option<(Instant, Arc<Listing>)>>,
    /// One fetch per file at a time: opening a file while the worker downloads it waits.
    fetching: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Files whose original could not be fetched since the app started; not retried in the
    /// background until a restart.
    failed: Mutex<HashSet<String>>,
    /// Files the sync folder did not take or give, the longest waiting first. They move after
    /// every other file, so one the folder always refuses does not keep the rest waiting. The
    /// error cannot tell: a server that refuses a large upload often just closes the connection.
    postponed: Mutex<Vec<String>>,
    /// Deleted files whose booru favorites could not be removed since the app started; not
    /// retried in the background until a restart.
    unfavorite_failed: Mutex<HashSet<String>>,
    /// Files handed to the system's background downloads and not yet reported, by SHA-256, with
    /// the key each transfer runs under.
    enqueued: Mutex<HashMap<String, String>>,
    /// A transfer or an install found no room on the device; set until one succeeds again.
    disk_full: std::sync::atomic::AtomicBool,
    /// What the worker is doing; `Null` until its first pass reports.
    pub(crate) status: Mutex<Value>,
    /// When each file, by id, was last opened since the app started.
    opened: Mutex<HashMap<String, Instant>>,
    /// Files, by id, whose original opening them downloaded since the app started. Keeping one of
    /// these and then undoing it frees it again, as if the button had downloaded it.
    downloaded_by_opening: Mutex<HashSet<String>>,
    pub(crate) wake: tokio::sync::Notify,
    /// Wakes the preview loop, which waits apart from the originals worker.
    pub(crate) previews_wake: tokio::sync::Notify,
    /// Wakes the preview loop for a favorite saved here without a thumbnail.
    pub(crate) favorite_wake: tokio::sync::Notify,
}

impl Job {
    pub(crate) fn opened(&self, id: &str) {
        self.opened
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_owned(), Instant::now());
    }

    pub(crate) fn downloaded_by_opening(&self, id: &str) {
        self.downloaded_by_opening
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.to_owned());
    }

    /// Lets a file the person opened leave this device at the next clean-up.
    fn release(&self, id: &str) {
        self.opened
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
    }

    fn set_status(&self, value: Value) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = value;
    }
}

async fn listing(db: &Database, folder: &Folder, fresh: bool) -> Result<Arc<Listing>> {
    if !fresh {
        if let Some((at, listing)) = &*db
            .originals
            .listing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
        {
            if at.elapsed() < LISTING_AGE {
                return Ok(listing.clone());
            }
        }
    }
    let listing = Arc::new(Listing {
        media: by_hash(folder.list(MEDIA).await?),
        thumbs: by_hash(folder.list(THUMBS).await?),
    });
    *db.originals
        .listing
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), listing.clone()));
    Ok(listing)
}

/// Puts the files that did not move last time after the others.
fn postponed_last<T>(db: &Database, files: &mut [T], sha: impl Fn(&T) -> &str) {
    let postponed = db
        .originals
        .postponed
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    files.sort_by_cached_key(|file| postponed.iter().position(|known| known == sha(file)));
}

/// Notes whether a file moved. `true` when it did not move last time either.
fn note_move(db: &Database, sha: &str, moved: bool) -> bool {
    let mut postponed = db
        .originals
        .postponed
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let known = postponed.iter().position(|known| known == sha);
    if let Some(index) = known {
        postponed.remove(index);
    }
    if !moved {
        postponed.push(sha.to_owned());
    }
    known.is_some()
}

fn forget_listing(db: &Database) {
    *db.originals
        .listing
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = None;
}

/// Local thumbnails are named from the first 12 hex digits of the hash; the folder uses the
/// whole hash, so a listing finds them. Returns the rule's suffix (`.jpg`, `-crop.jpg`, ...).
fn thumbnail_suffix(name: &str, prefix: usize) -> Option<&str> {
    let suffix = name.get(prefix..)?;
    [
        ".jpg",
        media::CROPPED_THUMB_SUFFIX,
        media::LEGACY_ANIMATED_THUMB_SUFFIX,
        media::MOTION_POSTER_SUFFIX,
        media::MIDDLE_THUMB_SUFFIX,
        media::PICKED_THUMB_SUFFIX,
    ]
    .contains(&suffix)
    .then_some(suffix)
}

/// Whether thumbnail `newer` should take the place of `older`: there is none yet, or `newer` comes
/// from a newer video frame rule. Never the other way, so a device that has not made its video
/// thumbnails again cannot bring back a black one.
fn replaces_thumbnail(newer: &str, older: Option<&String>) -> bool {
    older.is_none_or(|older| {
        media::video_thumbnail_rule(newer) > media::video_thumbnail_rule(older)
            // Only a GIF gets a motion poster, and a still one never animates its tile.
            || (newer.ends_with(media::MOTION_POSTER_SUFFIX)
                && !older.ends_with(media::MOTION_POSTER_SUFFIX)
                && media::video_thumbnail_rule(older) == 0)
    })
}

fn extension(path: &str) -> Option<String> {
    let extension = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    media::detect_kind(Path::new(&format!("file.{extension}"))).map(|_| extension)
}

/// The hash, path, library folder and thumbnail of a file on this device.
type LocalFile = (String, String, String, Option<String>);

/// Uploads every original and thumbnail of this device that the folder lacks.
async fn upload(db: &Database, folder: &Folder, listing: &Listing) -> Result<()> {
    let rows: Vec<LocalFile> = db
        .call(|c| {
            let mut s = c.prepare(
                "SELECT f.sha256, f.path, folders.path, f.thumb_path FROM files f
                 JOIN library_folders folders ON folders.id = f.folder_id
                 WHERE f.location_type = 'LOCAL' AND f.sha256 NOT IN (SELECT sha256 FROM trash) GROUP BY f.sha256",
            )?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let mut missing: Vec<_> = rows
        .into_iter()
        .filter(|(sha, _, _, thumb)| {
            !listing.media.contains_key(sha)
                || thumb
                    .as_deref()
                    .is_some_and(|thumb| replaces_thumbnail(thumb, listing.thumbs.get(sha)))
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    folder.create_folder(MEDIA).await?;
    folder.create_folder(THUMBS).await?;
    postponed_last(db, &mut missing, |(sha, ..)| sha);
    let total = missing.len();
    for (done, file) in missing.iter().enumerate() {
        db.originals
            .set_status(json!({"state": "uploading", "done": done, "total": total, "error": null}));
        let (sha, path, root, thumb) = file;
        let moved = async {
            // A file whose original stays out of the folder keeps its thumbnail out too.
            if !listing.media.contains_key(sha)
                && !upload_original(db, folder, sha, path, root).await?
            {
                return Ok(());
            }
            if let Some(thumb) = thumb {
                upload_thumbnail(db, folder, listing, sha, thumb).await?;
            }
            Ok(())
        }
        .await;
        note_move(db, sha, moved.is_ok());
        if moved.is_err() {
            forget_listing(db);
            return moved;
        }
    }
    Ok(())
}

/// Copies the original of `sha`, stored at `path` under the library folder `root`, into the folder.
/// Returns `false` when the file has no extension or is no longer on this device.
async fn upload_original(
    db: &Database,
    folder: &Folder,
    sha: &str,
    path: &str,
    root: &str,
) -> Result<bool> {
    let Some(extension) = extension(path) else {
        return Ok(false);
    };
    // A file deleted outside GoonCave since the last scan, alone or with its folder, must not stop
    // every other upload.
    let Some(local) = on_disk(db, root, path).await else {
        eprintln!(
            "Skipped uploading {}: the file is no longer on this device. The next folder scan removes it.",
            &sha[..12]
        );
        return Ok(false);
    };
    folder
        .put_file(&format!("{MEDIA}{sha}.{extension}"), &local)
        .await?;
    let stored = sha.to_owned();
    db.call(move |c| {
        c.execute(
            "INSERT OR IGNORE INTO sync_folder_originals (sha256) VALUES (?1)",
            [stored],
        )?;
        Ok(true)
    })
    .await
}

/// Copies the local thumbnail `thumb` of `sha` into the folder when it is better than the one
/// the folder holds, and deletes that older one.
async fn upload_thumbnail(
    db: &Database,
    folder: &Folder,
    listing: &Listing,
    sha: &str,
    thumb: &str,
) -> Result<()> {
    let older = listing.thumbs.get(sha);
    let Some(name) = Path::new(thumb)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| replaces_thumbnail(name, older))
    else {
        return Ok(());
    };
    let local = db.library().thumbnails.join(name);
    let Some(suffix) = thumbnail_suffix(name, 12) else {
        return Ok(());
    };
    if !tokio::fs::try_exists(&local).await? {
        return Ok(());
    }
    let stored = format!("{sha}{suffix}");
    folder
        .put_file(&format!("{THUMBS}{stored}"), &local)
        .await?;
    if let Some(older) = older.filter(|older| **older != stored) {
        folder.delete(&format!("{THUMBS}{older}")).await?;
    }
    Ok(())
}

/// Where the file at `path` in the library folder `root` is, or `None` when it cannot be used.
async fn on_disk(db: &Database, root: &str, path: &str) -> Option<std::path::PathBuf> {
    let local = db
        .library()
        .resolve_file(Path::new(root), Path::new(path))
        .ok()?;
    tokio::fs::try_exists(&local).await.ok()?.then_some(local)
}

/// Gives files missing on this device the thumbnail another device stored in the folder, or a
/// better one than they have (see `replaces_thumbnail`).
async fn fetch_thumbnails(db: &Database, folder: &Folder, listing: &Listing) -> Result<()> {
    let mut wanted: Vec<(String, Option<String>)> = db
        .call(|c| {
            let mut s = c.prepare(
                "SELECT DISTINCT sha256, thumb_path FROM files WHERE location_type = 'REMOTE'",
            )?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let directory = db.library().thumbnails.clone();
    tokio::fs::create_dir_all(&directory).await?;
    postponed_last(db, &mut wanted, |(sha, _)| sha);
    for (sha, previous) in wanted {
        let Some(name) = listing
            .thumbs
            .get(&sha)
            .filter(|name| replaces_thumbnail(name, previous.as_ref()))
        else {
            continue;
        };
        let Some(suffix) = thumbnail_suffix(name, 64) else {
            continue;
        };
        let target = directory.join(format!("{}{suffix}", &sha[..12]));
        if !tokio::fs::try_exists(&target).await? {
            let part = tempfile::Builder::new()
                .prefix(".thumbnail-")
                .tempfile_in(&directory)?;
            let got = folder
                .download(&format!("{THUMBS}{name}"), part.path(), MAX_THUMBNAIL_BYTES)
                .await;
            let postponed = note_move(db, &sha, got.is_ok());
            match got {
                Ok(Some(_)) => {}
                Ok(None) => continue,
                // Only thumbnails that failed before are left, so previews can come from sites.
                Err(error) if postponed => {
                    eprintln!("Cannot fetch the thumbnail of {sha}: {error}");
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
            part.persist(&target).map_err(|e| Error::Io(e.error))?;
        }
        let stored = target.to_string_lossy().into_owned();
        let orphan = db
            .call(move |c| {
                c.execute(
                    &format!("UPDATE files SET thumb_path = ?1, updated_at = {NOW} WHERE sha256 = ?2 AND location_type = 'REMOTE'"),
                    params![stored, sha],
                )?;
                Ok(match previous {
                    Some(previous) if !library::thumb_in_use(c, &previous)? => vec![previous],
                    _ => Vec::new(),
                })
            })
            .await?;
        library::remove_thumbnails(&directory, orphan).await;
    }
    Ok(())
}

/// Why a file missing here still has no preview, by SHA-256, for the gallery tile. `true` when
/// asking the site again can help.
static PREVIEW_PROBLEMS: std::sync::LazyLock<Mutex<HashMap<String, (String, bool)>>> =
    std::sync::LazyLock::new(Mutex::default);
/// Previews asked of the sites per batch, so a site is not asked for hundreds at once.
const SITE_PREVIEWS_PER_BATCH: usize = 20;

pub(crate) fn preview_problem(sha: &str) -> Option<String> {
    PREVIEW_PROBLEMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(sha)
        .map(|(message, _)| message.clone())
}

fn note_preview_problem(sha: &str, message: String, retry: bool) {
    PREVIEW_PROBLEMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(sha.to_owned(), (message, retry));
}

async fn preview_thumbnail(
    t: &Transport,
    site: &boorus::Site,
    url: &str,
    directory: &Path,
    sha: &str,
) -> Result<PathBuf> {
    let image = crate::gallery_matches::download(t, site, url).await?;
    let probe = media::probe(image.path(), media::MediaKind::Image).await?;
    media::thumbnail(
        image.path(),
        media::MediaKind::Image,
        probe,
        directory,
        &sha[..12],
        true,
    )
    .await
}

/// Gives a booru favorite at `location` that has no preview here the post's preview from its
/// site. Favorites not tried yet go first, so ones that keep failing do not
/// hold back the rest; a deleted post or a site no longer in Accounts is not asked again until
/// a restart. A site that cannot answer is skipped for the rest of the batch. Returns `true` when
/// more never-tried favorites wait and no site refused, so the caller should ask again at once.
async fn site_previews(
    db: &Database,
    t: &Transport,
    location: &'static str,
    sites: impl std::future::Future<Output = Result<Vec<boorus::Site>>>,
) -> Result<bool> {
    // One row per favorite without a preview: bounded by the library.
    let candidates: Vec<(String, String, String)> = db
        .call(move |c| {
            let mut s = c.prepare(
                "SELECT f.sha256, MIN(fav.provider), MIN(fav.remote_id) FROM files f
                 JOIN favorite_items fav ON fav.user_id = ?1 AND fav.file_path = f.path
                 WHERE f.location_type = ?2 AND f.thumb_path IS NULL
                 GROUP BY f.sha256",
            )?;
            let rows = s
                .query_map([OWNER_ID, location], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let mut wanted: Vec<(bool, (String, String, String))> = {
        let problems = PREVIEW_PROBLEMS.lock().unwrap_or_else(|p| p.into_inner());
        candidates
            .into_iter()
            .filter_map(|row| match problems.get(&row.0) {
                None => Some((false, row)),
                Some((_, true)) => Some((true, row)),
                Some((_, false)) => None,
            })
            .collect()
    };
    if wanted.is_empty() {
        return Ok(false);
    }
    wanted.sort_by_key(|(tried, _)| *tried);
    let untried = wanted.iter().filter(|(tried, _)| !tried).count();
    let sites = sites.await?;
    let directory = db.library().thumbnails.clone();
    let mut down = HashSet::new();
    for (_, (sha, provider, remote_id)) in wanted.into_iter().take(SITE_PREVIEWS_PER_BATCH) {
        if down.contains(&provider) {
            continue;
        }
        let Some(site) = sites
            .iter()
            .find(|s| s.enabled && booru_favorites::provider(s) == provider)
        else {
            note_preview_problem(&sha, "The site of this favorite is turned off or no longer in Accounts, so there is no preview.".into(), false);
            continue;
        };
        let post = match crate::booru_engines::single(t, site, &remote_id).await {
            Ok(Some(post)) => post,
            Ok(None) => {
                note_preview_problem(
                    &sha,
                    format!(
                        "{} no longer has this post, so there is no preview.",
                        site.name
                    ),
                    false,
                );
                continue;
            }
            Err(error) => {
                eprintln!(
                    "[developer] No preview from {} for post {remote_id}: {error}",
                    site.name
                );
                note_preview_problem(
                    &sha,
                    format!(
                        "{} did not give the preview: {error} GoonCave asks again in a minute.",
                        site.name
                    ),
                    true,
                );
                down.insert(provider);
                continue;
            }
        };
        // A video post's sample is the video itself on some engines; the preview is a picture.
        let mut made = Err(Error::Remote("The post has no preview picture.".into()));
        for url in ["sampleUrl", "previewUrl"]
            .iter()
            .filter_map(|key| post[*key].as_str())
        {
            made = preview_thumbnail(t, site, url, &directory, &sha).await;
            if made.is_ok() {
                break;
            }
        }
        match made {
            Ok(thumb) => {
                PREVIEW_PROBLEMS
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&sha);
                let stored = thumb.to_string_lossy().into_owned();
                db.call(move |c| {
                    c.execute(
                        // The original may have left this device or come back meanwhile.
                        &format!("UPDATE files SET thumb_path = ?1, updated_at = {NOW} WHERE sha256 = ?2 AND thumb_path IS NULL"),
                        params![stored, sha],
                    )?;
                    Ok(())
                })
                .await?;
            }
            Err(error) => {
                eprintln!(
                    "[developer] No preview picture from {} for post {remote_id}: {error}",
                    site.name
                );
                note_preview_problem(&sha, format!("The preview from {} could not be used: {error} GoonCave tries again later.", site.name), true);
            }
        }
    }
    Ok(untried > SITE_PREVIEWS_PER_BATCH && down.is_empty())
}

/// Records which originals the folder holds, so sync shares a file's records only once another
/// device can open it. Rows of files missing here that neither the folder nor a booru can give
/// any more leave the Gallery; their records wait until an original comes back.
async fn note_folder(db: &Database, listing: &Listing) -> Result<()> {
    let listed: HashSet<String> = listing.media.keys().cloned().collect();
    let orphans = db
        .call(move |c| {
            let tx = c.transaction()?;
            let noted: HashSet<String> = tx
                .prepare("SELECT sha256 FROM sync_folder_originals")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for sha in noted.difference(&listed) {
                tx.execute("DELETE FROM sync_folder_originals WHERE sha256 = ?1", [sha])?;
            }
            for sha in listed.difference(&noted) {
                tx.execute(
                    "INSERT INTO sync_folder_originals (sha256) VALUES (?1)",
                    [sha],
                )?;
            }
            let unreachable: Vec<String> = tx
                .prepare(
                    "SELECT f.id FROM files f WHERE f.location_type = 'REMOTE'
                       AND f.sha256 NOT IN (SELECT sha256 FROM sync_folder_originals)
                       AND NOT EXISTS (SELECT 1 FROM favorite_items fav
                         WHERE fav.user_id = ?1 AND fav.file_path = f.path)
                       AND NOT EXISTS (SELECT 1 FROM sync_records
                         WHERE kind = 'favorite' AND json_extract(data, '$.sha256') = f.sha256)",
                )?
                .query_map([OWNER_ID], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let orphans = library::forget_files(&tx, &unreachable)?;
            tx.commit()?;
            Ok(orphans)
        })
        .await?;
    library::remove_thumbnails(&db.library().thumbnails, orphans).await;
    Ok(())
}

/// Records of files that were waiting before every device showed the whole library come back
/// once the folder stores their original: then the file still exists somewhere.
async fn recall_set_aside(db: &Database, listing: &Listing) -> Result<()> {
    let stored: HashSet<String> = listing.media.keys().map(|sha| sync::key(&[sha])).collect();
    let recalled = db
        .call(move |c| {
            let tx = c.transaction()?;
            let aside: Vec<String> = tx
                .prepare("SELECT record_key FROM sync_records WHERE kind = 'file' AND applied = 2")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let returned: Vec<String> = aside
                .into_iter()
                .filter(|key| stored.contains(key))
                .collect();
            let recalled = tx.execute(
                "UPDATE sync_records SET applied = 0
                 WHERE kind = 'file' AND record_key IN (SELECT value FROM json_each(?1))",
                [json!(returned).to_string()],
            )?;
            tx.commit()?;
            Ok(recalled)
        })
        .await?;
    if recalled > 0 {
        db.sync.wake.notify_one();
    }
    Ok(())
}

/// How long opening a favorite waits for the sync folder to say whether it has the original
/// before asking the favorite's site.
const FOLDER_ANSWER: Duration = Duration::from_secs(5);

/// Brings the original of a file missing on this device: from the sync folder, otherwise from
/// one of its booru favorites. Returns once the file's row is `LOCAL`.
pub(crate) async fn fetch(db: &Database, id: &str) -> Result<()> {
    let lookup = id.to_owned();
    let row = move |c: &mut Connection| -> Result<Option<(String, i64, String, String)>> {
        Ok(c.query_row(
            "SELECT sha256, size_bytes, location_type, path FROM files WHERE id = ?1",
            [&lookup],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?)
    };
    let Some((sha, ..)) = db.call(row.clone()).await? else {
        return Err(Error::Invalid("File not found.".into()));
    };
    exclusive(db, &sha, fetch_locked(db, row)).await
}

/// Runs `work` while nothing else fetches or installs the file with `sha`.
async fn exclusive<T>(
    db: &Database,
    sha: &str,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    let lock = db
        .originals
        .fetching
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(sha.to_owned())
        .or_default()
        .clone();
    let fetching = lock.lock().await;
    let result = work.await;
    drop(fetching);
    let mut map = db
        .originals
        .fetching
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    // The map and this call hold the only references: nobody else waits on this file.
    if Arc::strong_count(&lock) == 2 {
        map.remove(sha);
    }
    result
}

async fn fetch_locked(
    db: &Database,
    row: impl Fn(&mut Connection) -> Result<Option<(String, i64, String, String)>>
        + Clone
        + Send
        + 'static,
) -> Result<()> {
    let Some((sha, size, location, path)) = db.call(row.clone()).await? else {
        return Err(Error::Invalid("File not found.".into()));
    };
    if location == "LOCAL" {
        return Ok(());
    }
    let mut folder_error = None;
    let mut unanswered = None;
    if let Some(folder) = sync::connected_folder(db).await? {
        // The folder may have the original even when the sites cannot be read; reading them
        // again below reports why.
        let favorite = favorite_posts(db, path.clone())
            .await
            .is_ok_and(|posts| !posts.is_empty());
        match from_folder(db, &folder, &sha, size, favorite.then_some(FOLDER_ANSWER)).await {
            Ok(Some(true)) => return Ok(()),
            Ok(Some(false)) => {}
            Ok(None) => unanswered = Some(folder),
            Err(error) => folder_error = Some(error),
        }
    }
    // Also waits out a sync pass, which links synced files to their favorites.
    let posts = {
        let _writes = db.favorites.writes.lock().await;
        favorite_posts(db, path).await?
    };
    for (site, remote_id) in posts {
        let provider = booru_favorites::provider(&site);
        // Downloaded without the lock, so other favorite changes do not wait for it.
        let download =
            favorite_library::fetch(db, &Transport::default(), &site, &remote_id, None).await;
        let _writes = db.favorites.writes.lock().await;
        let Some((.., location, path)) = db.call(row.clone()).await? else {
            return Err(Error::Invalid("File not found.".into()));
        };
        if location == "LOCAL" {
            return Ok(());
        }
        let saved = match download {
            Ok(_) if !is_favorite(db, path, &provider, &remote_id).await? => continue,
            Ok(download) => favorite_library::save(db, &site, &remote_id, download).await,
            Err(error) => Err(error),
        };
        match saved {
            Ok(_) => {
                if db
                    .call(row.clone())
                    .await?
                    .is_none_or(|(.., location, _)| location == "LOCAL")
                {
                    return Ok(());
                }
            }
            Err(error) => eprintln!("Cannot fetch {sha} from {provider}: {error}"),
        }
    }
    if let Some(folder) = unanswered {
        match from_folder(db, &folder, &sha, size, None).await {
            Ok(Some(true)) => return Ok(()),
            Ok(_) => {}
            Err(error) => folder_error = Some(error),
        }
    }
    Err(folder_error.unwrap_or_else(|| {
        Error::Remote("This file is not on this device, and neither the sync folder nor a booru favorite has its original. Open GoonCave on a device that has it and turn on Sync pictures and videos in Backup & sync.".into())
    }))
}

/// The booru favorites of the file at `path`, with the site each belongs to. A favorite whose
/// site was removed is left out.
async fn favorite_posts(db: &Database, path: String) -> Result<Vec<(boorus::Site, String)>> {
    let favorites: Vec<(String, String)> = db
        .call(move |c| {
            let mut s = c.prepare(
                "SELECT provider, remote_id FROM favorite_items WHERE user_id = ?1 AND file_path = ?2",
            )?;
            let rows = s
                .query_map(params![OWNER_ID, path], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    if favorites.is_empty() {
        return Ok(Vec::new());
    }
    let sites = boorus::sites(db).await?;
    Ok(favorites
        .into_iter()
        .filter_map(|(provider, remote_id)| {
            let site = sites
                .iter()
                .find(|s| booru_favorites::provider(s) == provider)?;
            Some((site.clone(), remote_id))
        })
        .collect())
}

/// Whether the file at `path` is still the favorite `remote_id` of `provider`: the person may
/// have removed it while its file downloaded.
async fn is_favorite(db: &Database, path: String, provider: &str, remote_id: &str) -> Result<bool> {
    Ok(favorite_posts(db, path)
        .await?
        .iter()
        .any(|(site, id)| booru_favorites::provider(site) == provider && id == remote_id))
}

/// The name and extension of the original in the folder, or `None` when the folder does not hold it.
async fn listed_original(
    db: &Database,
    folder: &Folder,
    sha: &str,
) -> Result<Option<(String, String)>> {
    let mut listing = listing(db, folder, false).await?;
    if !listing.media.contains_key(sha) {
        listing = self::listing(db, folder, true).await?;
    }
    let Some(name) = listing.media.get(sha).cloned() else {
        return Ok(None);
    };
    Ok(extension(&name).map(|extension| (name, extension)))
}

/// Downloads the original from the folder into `Synced` and imports it. Returns `false` when
/// the folder does not hold it, and `None` when the folder has not said so within `answer`.
/// The download itself has no such limit, so a large original is never cut.
async fn from_folder(
    db: &Database,
    folder: &Folder,
    sha: &str,
    size: i64,
    answer: Option<Duration>,
) -> Result<Option<bool>> {
    let listed = listed_original(db, folder, sha);
    let listed = match answer {
        Some(limit) => match tokio::time::timeout(limit, listed).await {
            Ok(listed) => listed?,
            Err(_) => {
                eprintln!("[developer] The sync folder has not said within {} s whether it has an original, so the favorite's site is asked", limit.as_secs());
                return Ok(None);
            }
        },
        None => listed.await?,
    };
    let Some((name, extension)) = listed else {
        return Ok(Some(false));
    };
    let (folder_id, directory) = db.call(|c| synced_folder(c)).await?;
    let part = tempfile::Builder::new()
        .prefix(".original-")
        .tempfile_in(&directory)?;
    let limit = u64::try_from(size).unwrap_or(0);
    let got = folder
        .download(&format!("{MEDIA}{name}"), part.path(), limit)
        .await?;
    install_from_folder(
        db,
        &folder_id,
        &directory,
        sha,
        &extension,
        part.path(),
        got.as_deref(),
    )
    .await?;
    Ok(Some(true))
}

/// Adds the original downloaded to `part` to the library if its SHA-256, `got`, is `sha`.
async fn install_from_folder(
    db: &Database,
    folder_id: &str,
    directory: &Path,
    sha: &str,
    extension: &str,
    part: &Path,
    got: Option<&str>,
) -> Result<()> {
    if got != Some(sha) {
        return Err(Error::Remote(
            "The copy of this file in the WebDAV folder is damaged. Open GoonCave on the device that has it to upload it again.".into(),
        ));
    }
    let target = directory.join(format!("{sha}.{extension}"));
    tokio::fs::rename(part, &target).await?;
    library::import(db, folder_id, &target, None).await?;
    Ok(())
}

/// Each GIF is downloaded whole and decoded frame by frame; as many at once as Explore.
static REMOTE_MOTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// Larger GIFs keep a still tile rather than spend that much traffic on a thumbnail.
const MAX_MOTION_SOURCE_BYTES: i64 = 25 << 20;

/// Makes an animated tile from the original of a GIF on this device, or from a temporary copy
/// of a remote one. Each device encodes the video in a format its own player reads. Returns
/// whether `video` exists afterwards; failures are already in the log.
pub(crate) async fn remote_motion(db: &Database, poster: &Path, video: &Path) -> Result<bool> {
    // A tile that leaves the screen cancels its request and drops this future, so the slots go
    // to the tiles still in view.
    let made = make_remote_motion(db, poster, video, &Transport::default()).await;
    if let Err(error) = &made {
        eprintln!("Cannot make the animated tile of a GIF: {error}");
    }
    made
}

async fn make_remote_motion(
    db: &Database,
    poster: &Path,
    video: &Path,
    transport: &Transport,
) -> Result<bool> {
    let skipped = |reason: &str| {
        eprintln!(
            "[developer] No animated tile for {}: {reason}",
            poster.display()
        );
        Ok(false)
    };
    let stored = poster.to_string_lossy().into_owned();
    let Some((sha, size, width, height, path, local_root)) = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT f.sha256, f.size_bytes, f.width, f.height, f.path,
                   CASE f.location_type WHEN 'LOCAL' THEN lf.path END
                 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                 WHERE f.thumb_path = ?1 ORDER BY f.location_type LIMIT 1",
                [stored],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?)
        })
        .await?
    else {
        return skipped("no file has this preview");
    };
    let local = match local_root {
        Some(root) => Some(
            db.library()
                .resolve_file(Path::new(&root), Path::new(&path))?,
        ),
        None => None,
    };
    if local.as_deref().is_some_and(|path| !media::is_gif(path)) {
        return skipped("the file is not a GIF");
    }
    if local.is_none() && size > MAX_MOTION_SOURCE_BYTES {
        return skipped("the GIF is too large to download for a preview");
    }
    let _slot = REMOTE_MOTION
        .acquire()
        .await
        .map_err(|_| Error::Storage("The animated tile request was cancelled.".into()))?;
    // Another tile of the same GIF may have made it while this one waited.
    if tokio::fs::try_exists(video).await? {
        return Ok(true);
    }
    let temp = db.library().temp.clone();
    tokio::fs::create_dir_all(&temp).await?;
    let work = tempfile::tempdir_in(&temp)?;
    let gif = work.path().join("source.gif");
    let limit = u64::try_from(size).unwrap_or(0);
    let mut downloaded = false;
    let folder = match local {
        Some(_) => None,
        None => sync::connected_folder(db).await?,
    };
    if let Some(folder) = folder {
        match listing(db, &folder, false).await {
            Ok(listing) => {
                if let Some(name) = listing
                    .media
                    .get(&sha)
                    .filter(|name| extension(name) == Some("gif".into()))
                {
                    match folder.download(&format!("{MEDIA}{name}"), &gif, limit).await {
                        Ok(hash) => downloaded = hash.as_deref() == Some(sha.as_str()),
                        Err(error) => eprintln!("[developer] Cannot fetch a GIF preview source from the sync folder: {error}"),
                    }
                }
            }
            Err(error) => {
                eprintln!("[developer] Cannot list the sync folder for a GIF preview: {error}")
            }
        }
    }
    let provider_source;
    let source = if let Some(local) = &local {
        local.as_path()
    } else if downloaded {
        gif.as_path()
    } else {
        let Some(source) = provider_motion_source(db, transport, path, &sha).await? else {
            return skipped("neither the sync folder nor a provider supplied the original GIF");
        };
        provider_source = source;
        provider_source.path()
    };
    let directory = video
        .parent()
        .ok_or_else(|| Error::Storage("Missing thumbnail directory".into()))?;
    let video_name = video
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::Storage("Invalid thumbnail name".into()))?;
    // FFmpeg picks the format from the extension, so the partial name keeps it. A dropped
    // request (the tile left the screen) deletes it.
    let pending = tempfile::Builder::new()
        .prefix(".partial-")
        .suffix(&format!("-{video_name}"))
        .tempfile_in(directory)?
        .into_temp_path();
    media::encode_motion(source, &pending, media::is_strip(width, height)).await?;
    pending.persist(video).map_err(|e| Error::Io(e.error))?;
    Ok(true)
}

async fn provider_motion_source(
    db: &Database,
    transport: &Transport,
    path: String,
    sha: &str,
) -> Result<Option<tempfile::NamedTempFile>> {
    let favorites = db
        .call(move |c| {
            let mut stmt = c.prepare(
                "SELECT provider, file_url FROM favorite_items
             WHERE user_id = ?1 AND file_path = ?2 AND file_url IS NOT NULL",
            )?;
            let rows = stmt
                .query_map(params![OWNER_ID, path], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    if favorites.is_empty() {
        return Ok(None);
    }
    let sites = boorus::sites(db).await?;
    for (provider, raw) in favorites {
        let Ok(mut url) = reqwest::Url::parse(&raw) else {
            continue;
        };
        if extension(url.path()).as_deref() != Some("gif") {
            continue;
        }
        let Some(site) = sites
            .iter()
            .find(|site| site.enabled && booru_favorites::provider(site) == provider)
        else {
            continue;
        };
        url.set_fragment(None);
        match crate::gallery_matches::download(transport, site, url.as_str()).await {
            Ok(source) => {
                let path = source.path().to_owned();
                let hash = tokio::task::spawn_blocking(move || library::sha256_of(&path))
                    .await
                    .map_err(|error| Error::Storage(error.to_string()))??;
                if hash == sha {
                    return Ok(Some(source));
                }
                eprintln!("[developer] The provider GIF has changed since it was saved");
            }
            Err(error) => eprintln!(
                "[developer] Cannot fetch a GIF preview source from its provider: {error}"
            ),
        }
    }
    Ok(None)
}

/// How many files wait in the system's background downloads at once.
const MAX_OUTSTANDING: usize = 12;
const FULL: &str =
    "This device is full. Free some space and GoonCave downloads the rest by itself.";
const FOLDER_KEY: &str = "folder:";
const FAVORITE_KEY: &str = "favorite:";

/// What a background transfer downloads, from its key.
enum Key<'a> {
    Folder {
        sha: &'a str,
    },
    Favorite {
        sha: &'a str,
        provider: &'a str,
        remote_id: &'a str,
    },
}

impl<'a> Key<'a> {
    fn parse(key: &'a str) -> Option<Self> {
        if let Some(sha) = key.strip_prefix(FOLDER_KEY) {
            return Some(Self::Folder { sha });
        }
        let mut parts = key.strip_prefix(FAVORITE_KEY)?.splitn(3, ':');
        Some(Self::Favorite {
            sha: parts.next()?,
            provider: parts.next()?,
            remote_id: parts.next()?,
        })
    }

    fn sha(&self) -> &'a str {
        match self {
            Self::Folder { sha } | Self::Favorite { sha, .. } => sha,
        }
    }
}

fn is_full(error: &Error) -> bool {
    matches!(error, Error::Io(error) if error.kind() == std::io::ErrorKind::StorageFull)
}

/// The size and path of a file with `sha` this device lacks.
async fn remote_row(db: &Database, sha: &str) -> Result<Option<(i64, String)>> {
    let sha = sha.to_owned();
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT size_bytes, path FROM files WHERE sha256 = ?1 AND location_type = 'REMOTE' LIMIT 1",
            [sha],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
    })
    .await
}

fn hand_over(
    db: &Database,
    transfers: &dyn Transfers,
    sha: &str,
    key: String,
    url: &str,
    headers: &[(String, String)],
    destination: &Path,
) {
    // Recorded first: a backend may report a failure before `enqueue` returns.
    db.originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(sha.to_owned(), key.clone());
    transfers.enqueue(&key, url, headers, destination);
}

/// Hands the download of the file with `sha` to the system, which goes on while the app is
/// suspended. Returns `false` when only this process can fetch it: no copy in the folder, or a
/// site that answers only the in-app browser.
async fn enqueue(db: &Database, transfers: &dyn Transfers, sha: &str) -> Result<bool> {
    let Some((_, path)) = remote_row(db, sha).await? else {
        return Ok(false);
    };
    match sync::connected_folder(db).await {
        Ok(Some(folder)) => match listed_original(db, &folder, sha).await {
            Ok(Some((name, extension))) => {
                let (_, directory) = db.call(|c| synced_folder(c)).await?;
                let (url, headers) = folder.download_request(&format!("{MEDIA}{name}"))?;
                let destination = directory.join(format!(".original-{sha}.{extension}"));
                let key = format!("{FOLDER_KEY}{sha}");
                hand_over(db, transfers, sha, key, &url, &headers, &destination);
                return Ok(true);
            }
            Ok(None) => {}
            Err(error) => eprintln!("Cannot list the sync folder for {sha}: {error}"),
        },
        Ok(None) => {}
        Err(error) => eprintln!("Cannot reach the sync folder for {sha}: {error}"),
    }
    let _writes = db.favorites.writes.lock().await;
    for (site, remote_id) in favorite_posts(db, path).await? {
        let plan = match favorite_library::plan(db, &Transport::default(), &site, &remote_id, None)
            .await
        {
            Ok(plan) => plan,
            Err(error) => {
                eprintln!(
                    "Cannot plan the download of {sha} from {}: {error}",
                    site.id
                );
                continue;
            }
        };
        let browser = crate::browser::get().is_some()
            && (crate::browser::serves(&plan.url)
                || crate::browser::media_site(&plan.url).is_some());
        if browser || tokio::fs::try_exists(&plan.target).await? {
            return Ok(false);
        }
        let mut headers: Vec<(String, String)> = booru_engines::headers(&site, true)?
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        headers.push(("user-agent".into(), USER_AGENT.into()));
        let provider = booru_favorites::provider(&site);
        let destination = plan
            .target
            .with_file_name(format!(".favorite-{sha}.{}", plan.extension));
        let key = format!("{FAVORITE_KEY}{sha}:{provider}:{remote_id}");
        hand_over(
            db,
            transfers,
            sha,
            key,
            plan.url.as_str(),
            &headers,
            &destination,
        );
        return Ok(true);
    }
    Ok(false)
}

/// Adds the file a background transfer downloaded to `part`, or notes why it could not be.
async fn install_transfer(db: &Database, key: &Key<'_>, part: &Path) -> Result<()> {
    let sha = key.sha();
    let Some((size, _)) = remote_row(db, sha).await? else {
        // The file arrived another way meanwhile, or left the library.
        return Ok(tokio::fs::remove_file(part).await?);
    };
    match key {
        Key::Folder { .. } => {
            if tokio::fs::metadata(part).await?.len() > u64::try_from(size).unwrap_or(0) {
                return Err(Error::Remote(
                    "A file in the WebDAV folder is larger than expected.".into(),
                ));
            }
            let extension = part
                .extension()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::Storage("A downloaded file has no extension.".into()))?;
            let hashed = part.to_owned();
            let got = tokio::task::spawn_blocking(move || library::sha256_of(&hashed))
                .await
                .map_err(|error| Error::Storage(error.to_string()))??;
            let (folder_id, directory) = db.call(|c| synced_folder(c)).await?;
            install_from_folder(db, &folder_id, &directory, sha, extension, part, Some(&got)).await
        }
        Key::Favorite {
            provider,
            remote_id,
            ..
        } => {
            let _writes = db.favorites.writes.lock().await;
            let Some((_, path)) = remote_row(db, sha).await? else {
                return Ok(tokio::fs::remove_file(part).await?);
            };
            if !is_favorite(db, path, provider, remote_id).await? {
                return Err(Error::Remote(
                    "This favorite was removed while its file was downloading.".into(),
                ));
            }
            let sites = boorus::sites(db).await?;
            let site = sites
                .iter()
                .find(|s| booru_favorites::provider(s) == *provider)
                .ok_or_else(|| Error::Remote("The site of this favorite was removed.".into()))?;
            favorite_library::adopt(db, &Transport::default(), site, remote_id, part).await?;
            Ok(())
        }
    }
}

/// A background transfer ended: adds its file to the library, or notes why it could not. See
/// [`transfers::finished`].
pub(crate) async fn transfer_finished(db: &Database, key: &str, outcome: Outcome) {
    let Some(parsed) = Key::parse(key) else {
        eprintln!("[developer] A background download reported a key GoonCave did not make: {key}");
        if let Outcome::Done(part) = outcome {
            remove_part(&part).await;
        }
        return;
    };
    let sha = parsed.sha();
    let forget = || {
        db.originals
            .enqueued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sha);
    };
    let result = match outcome {
        Outcome::Done(part) => {
            let installed = exclusive(db, sha, install_transfer(db, &parsed, &part)).await;
            if installed.is_err() {
                remove_part(&part).await;
            }
            installed
        }
        Outcome::Full => Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into()),
        Outcome::Failed(message) => Err(Error::Remote(message)),
        // Dropped on purpose, or by the system: the next pass downloads it again if it is wanted.
        Outcome::Cancelled => return forget(),
    };
    match result {
        Ok(()) => db.originals.disk_full.store(false, Ordering::Relaxed),
        Err(error) if is_full(&error) => {
            eprintln!("[developer] The device has no room for the original of {sha}");
            db.originals.disk_full.store(true, Ordering::Relaxed);
        }
        Err(error) => {
            eprintln!("Cannot fetch the original of {sha}: {error}");
            db.originals
                .failed
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(sha.to_owned());
        }
    }
    // Forgotten only now, so a pass meanwhile does not start the same download again.
    forget();
    let waiting = db
        .originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .len();
    // One pass lists the folder again, so it waits until the queue has room for a batch.
    if waiting <= MAX_OUTSTANDING / 2 {
        db.originals.wake.notify_one();
    }
}

async fn remove_part(part: &Path) {
    if let Err(error) = tokio::fs::remove_file(part).await {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Cannot remove {}: {error}", part.display());
        }
    }
}

/// The transfers the system still runs from an earlier launch of the app, by key.
pub(crate) fn transfers_pending(db: &Database, keys: &[String]) {
    let mut enqueued = db
        .originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    for key in keys {
        if let Some(parsed) = Key::parse(key) {
            enqueued.insert(parsed.sha().to_owned(), key.clone());
        }
    }
}

/// Fetches in the background every original this device keeps and lacks. With a background
/// download backend, the system downloads them, so the downloads go on while the app is suspended.
async fn download(db: &Database, keep_all: bool) -> Result<()> {
    let keeps = if keep_all { "1" } else { KEPT };
    // In the Gallery's order, so the files it opens on come first.
    let ids: Vec<(String, String)> = db
        .call(move |c| {
            let mut s = c.prepare(&format!(
                "SELECT f.id, f.sha256 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                 WHERE f.location_type = 'REMOTE' AND f.sha256 NOT IN (SELECT sha256 FROM trash) AND {keeps}
                 ORDER BY f.gallery_at DESC, f.sha256 DESC, f.id"
            ))?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let ids: Vec<_> = {
        let failed = db
            .originals
            .failed
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        ids.into_iter()
            .filter(|(_, sha)| !failed.contains(sha))
            .collect()
    };
    let transfers = transfers::get();
    if let Some(transfers) = &transfers {
        let wanted: HashSet<&str> = ids.iter().map(|(_, sha)| sha.as_str()).collect();
        db.originals
            .enqueued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|sha, key| {
                let keep = wanted.contains(sha.as_str());
                if !keep {
                    transfers.cancel(key);
                }
                keep
            });
    }
    let total = ids.len();
    for (done, (id, sha)) in ids.into_iter().enumerate() {
        db.originals.set_status(
            json!({"state": "downloading", "done": done, "total": total, "error": null}),
        );
        if let Some(transfers) = &transfers {
            // While the device is full one file is tried at a time, to find out when room returns.
            let limit = if db.originals.disk_full.load(Ordering::Relaxed) {
                1
            } else {
                MAX_OUTSTANDING
            };
            {
                let enqueued = db
                    .originals
                    .enqueued
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if enqueued.contains_key(&sha) {
                    continue;
                }
                if enqueued.len() >= limit {
                    break;
                }
            }
            match enqueue(db, transfers.as_ref(), &sha).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => {
                    eprintln!("Cannot start the download of {sha}: {error}");
                    db.originals
                        .failed
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(sha);
                    continue;
                }
            }
        }
        match fetch(db, &id).await {
            Ok(()) => db.originals.disk_full.store(false, Ordering::Relaxed),
            Err(error) if is_full(&error) => {
                eprintln!("[developer] The device has no room for the original of {sha}");
                db.originals.disk_full.store(true, Ordering::Relaxed);
                break;
            }
            Err(error) => {
                eprintln!("Cannot fetch the original of {sha}: {error}");
                db.originals
                    .failed
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(sha);
            }
        }
    }
    if db.originals.disk_full.load(Ordering::Relaxed) {
        return Err(Error::Storage(FULL.into()));
    }
    Ok(())
}

// ---- Trash -------------------------------------------------------------------------------

/// Forgets file rows whose originals were removed from disk on purpose. When no copy of the
/// content is left on this device, the file is recorded as already deleted for good: its row and
/// thumbnail are gone, so a trash entry could not restore the original, and the record stops
/// another device's records from bringing it back. Returns thumbnails no row uses any more.
pub(crate) fn forget_deleted(c: &mut Connection, ids: &[String]) -> Result<Vec<String>> {
    let tx = c.transaction()?;
    let mut hashes = Vec::new();
    for id in ids {
        if let Some(sha) = tx
            .query_row("SELECT sha256 FROM files WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            hashes.push(sha);
        }
    }
    let orphans = library::forget_files(&tx, ids)?;
    for sha in hashes {
        tx.execute(
            &format!(
                "INSERT INTO trash (sha256, trashed_at) SELECT ?1, {}
                WHERE NOT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1)
                ON CONFLICT(sha256) DO UPDATE SET trashed_at = excluded.trashed_at",
                purge_before()
            ),
            [sha],
        )?;
    }
    tx.commit()?;
    Ok(orphans)
}

/// Moves a file to the trash, or deletes it for good at once when the trash is off.
pub(crate) async fn delete(db: &Database, id: &str) -> Result<bool> {
    let lookup = id.to_owned();
    let found = db
        .call(move |c| {
            let sha: Option<String> = c
                .query_row(
                    "SELECT f.sha256 FROM files f JOIN library_folders lf ON lf.id = f.folder_id WHERE f.id = ?1",
                    [lookup],
                    |r| r.get(0),
                )
                .optional()?;
            let trash = read_setting(c, TRASH_KEY, &json!(true))?.as_bool() != Some(false);
            Ok(sha.map(|sha| (sha, trash)))
        })
        .await?;
    let Some((sha, trash)) = found else {
        return Ok(false);
    };
    if trash {
        unfavorite(db, &sha).await?;
    } else {
        let folder = match sync::connected_folder(db).await {
            Ok(folder) => folder,
            Err(error) => {
                eprintln!("Cannot reach the sync folder to delete {sha}: {error}");
                None
            }
        };
        purge_one(db, folder.as_ref(), &sha).await?;
    }
    // A file deleted for good keeps an expired entry, so other devices delete it too.
    let at = if trash {
        NOW.to_owned()
    } else {
        purge_before()
    };
    // The duplicate policy deletes a copy under this lock, after checking that the file it keeps
    // is not in the trash.
    let _writes = db.favorites.writes.lock().await;
    db.call(move |c| {
        c.execute(
            &format!(
                "INSERT INTO trash (sha256, trashed_at) VALUES (?1, {at})
                ON CONFLICT(sha256) DO UPDATE SET trashed_at = excluded.trashed_at"
            ),
            [sha],
        )?;
        Ok(())
    })
    .await?;
    Ok(true)
}

/// Removes a deleted file from its booru favorites now rather than when the trash empties, so
/// the site matches what the person did.
async fn unfavorite(db: &Database, sha: &str) -> Result<()> {
    let lookup = sha.to_owned();
    let paths: Vec<String> = db
        .call(move |c| {
            let mut s = c.prepare(
                "SELECT DISTINCT f.path FROM files f
                 JOIN favorite_items fi ON fi.user_id = ?2 AND fi.file_path = f.path WHERE f.sha256 = ?1",
            )?;
            let rows = s
                .query_map(params![lookup, OWNER_ID], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let _writes = db.favorites.writes.lock().await;
    for path in paths {
        favorite_library::reverse_before_delete(db, Path::new(&path)).await?;
    }
    Ok(())
}

/// Deletes for good every file whose time in the trash is over.
async fn purge(db: &Database, folder: Option<&Folder>) -> Result<()> {
    let reverse: Vec<String> = boorus::sites(db)
        .await?
        .iter()
        .filter(|s| s.public["siteReverseSyncEnabled"] == true)
        .map(booru_favorites::provider)
        .collect();
    let reverse = json!(reverse).to_string();
    // Files trashed while their favorites were left for the trash to remove, or whose removal failed.
    let trashed: Vec<String> = db
        .call(move |c| {
            let mut s = c.prepare(&format!(
                "SELECT DISTINCT t.sha256 FROM trash t JOIN files f ON f.sha256 = t.sha256
                 JOIN favorite_items fi ON fi.user_id = ?1 AND fi.file_path = f.path
                 WHERE t.trashed_at > {} AND fi.provider IN (SELECT value FROM json_each(?2))",
                purge_before()
            ))?;
            let rows = s
                .query_map(params![OWNER_ID, reverse], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    for sha in trashed {
        let failed = &db.originals.unfavorite_failed;
        if failed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&sha)
        {
            continue;
        }
        if let Err(error) = unfavorite(db, &sha).await {
            eprintln!("Cannot remove the favorites of deleted file {sha}: {error}");
            failed.lock().unwrap_or_else(|p| p.into_inner()).insert(sha);
        }
    }
    let expired: Vec<String> = db
        .call(|c| {
            let mut s = c.prepare(&format!(
                "SELECT sha256 FROM trash WHERE trashed_at <= {} AND sha256 IN (SELECT sha256 FROM files)",
                purge_before()
            ))?;
            let rows = s
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    // One file that cannot be purged, such as a booru that refuses the unfavorite, must not
    // hold back the others or the rest of the worker's pass.
    for sha in expired {
        if let Err(error) = purge_one(db, folder, &sha).await {
            eprintln!("Cannot delete {sha} for good yet: {error}");
        }
    }
    Ok(())
}

/// Deletes from the sync folder the originals and thumbnails of files deleted for good. A device
/// that was offline when it purged a file leaves its copy behind; this removes it.
async fn purge_folder(db: &Database, folder: &Folder, listing: &Listing) -> Result<()> {
    let expired: HashSet<String> = db
        .call(|c| {
            let mut s = c.prepare(&format!(
                "SELECT sha256 FROM trash WHERE trashed_at <= {} AND sha256 NOT IN (SELECT sha256 FROM files)",
                purge_before()
            ))?;
            let rows = s
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let mut removed = false;
    for (sha, name) in &listing.media {
        if expired.contains(sha) {
            folder.delete(&format!("{MEDIA}{name}")).await?;
            removed = true;
        }
    }
    for (sha, name) in &listing.thumbs {
        if expired.contains(sha) {
            folder.delete(&format!("{THUMBS}{name}")).await?;
            removed = true;
        }
    }
    if removed {
        forget_listing(db);
    }
    Ok(())
}

/// Removes the file from its booru favorites, then deletes every copy on this device and the
/// folder's original. A favorite that cannot be removed keeps the file for the next try.
async fn purge_one(db: &Database, folder: Option<&Folder>, sha: &str) -> Result<()> {
    let lookup = sha.to_owned();
    let copies: Vec<(String, String, String, String)> = db
        .call(move |c| {
            let mut s = c.prepare(
                "SELECT f.id, f.path, folders.path, f.location_type FROM files f
                 JOIN folders ON folders.id = f.folder_id WHERE f.sha256 = ?1",
            )?;
            let rows = s
                .query_map([lookup], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    // Held until the files are gone, so the duplicate policy cannot delete a copy in favor of one
    // of them.
    let writes = db.favorites.writes.lock().await;
    for (_, path, _, _) in &copies {
        favorite_library::reverse_before_delete(db, Path::new(path)).await?;
    }
    for (_, path, root, location) in &copies {
        if location != "LOCAL" {
            continue;
        }
        let path = db
            .library()
            .resolve_file(Path::new(root), Path::new(path))?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                eprintln!("Cannot delete {}: {error}", path.display());
                return Err(Error::Storage("GoonCave could not delete the file from disk. Check that the library folder is writable, then try again.".into()));
            }
        }
    }
    let ids: Vec<String> = copies.into_iter().map(|(id, ..)| id).collect();
    let kept = sha.to_owned();
    let orphans = db
        .call(move |c| {
            let tx = c.transaction()?;
            let orphans = library::forget_files(&tx, &ids)?;
            tx.execute("DELETE FROM kept_files WHERE sha256 = ?1", [kept])?;
            tx.commit()?;
            Ok(orphans)
        })
        .await?;
    drop(writes);
    library::remove_thumbnails(&db.library().thumbnails, orphans).await;
    // The folder copy goes now when the folder answers; otherwise the next pass of any device
    // removes it (see `purge_folder`).
    if let Some(folder) = folder {
        let removed = async {
            let listing = listing(db, folder, false).await?;
            if let Some(name) = listing.media.get(sha) {
                folder.delete(&format!("{MEDIA}{name}")).await?;
            }
            if let Some(name) = listing.thumbs.get(sha) {
                folder.delete(&format!("{THUMBS}{name}")).await?;
            }
            forget_listing(db);
            Result::Ok(())
        }
        .await;
        if let Err(error) = removed {
            eprintln!("Cannot delete {sha} from the sync folder yet: {error}");
        }
    }
    crate::duplicate_policy::notify(db, "local-library-changed").await;
    Ok(())
}

// ---- Worker ------------------------------------------------------------------------------

async fn pass(db: &Database) -> Result<()> {
    let folder = sync::connected_folder(db).await?;
    purge(db, folder.as_ref()).await?;
    let settings = db.call(|c| settings(c)).await?;
    let mut known = Arc::new(Listing::default());
    let mut moved = Ok(());
    if let Some(folder) = &folder {
        known = listing(db, folder, true).await?;
        let purged = purge_folder(db, folder, &known).await;
        note_folder(db, &known).await?;
        recall_set_aside(db, &known).await?;
        let uploaded = match settings.upload {
            true => upload(db, folder, &known).await,
            false => Ok(()),
        };
        moved = purged.and(uploaded);
        // One file the folder refuses must not stop the rest. A folder that no longer answers
        // must: every download would fail and wait for a restart.
        if moved.is_err() {
            known = listing(db, folder, true).await?;
        }
    }
    // A running scan may be finding the originals of remote rows right now, for example after the
    // library moved: downloading or freeing them meanwhile would fetch copies the disk already has.
    if db.scan.running.load(std::sync::atomic::Ordering::Relaxed) {
        return moved;
    }
    if !settings.keep_all {
        free_space(db, &known).await?;
    }
    download(db, settings.keep_all).await?;
    moved
}

/// Whether the system is downloading originals for this device.
fn transferring(db: &Database) -> bool {
    !db.originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_empty()
}

/// Moves originals between this device and the sync folder and empties the trash. Runs until
/// dropped.
async fn move_originals(db: Database) {
    loop {
        let result = pass(&db).await;
        db.originals.set_status(match &result {
            Ok(()) if transferring(&db) => json!({"state": "downloading", "error": null}),
            Ok(()) => json!({"state": "idle", "error": null}),
            Err(error) => {
                eprintln!("Moving originals failed: {error}");
                json!({"state": "error", "error": error.to_string()})
            }
        });
        tokio::select! {
            _ = db.originals.wake.notified() => {}
            _ = tokio::time::sleep(PERIOD) => {}
        }
    }
}

/// Gives files a preview. A favorite whose original is here without one, such as a WebM on
/// iPhone, gets its site's first: the folder only gives thumbnails of remote files, so one that
/// does not answer must not delay it. Remote files take the folder's thumbnail first, which costs
/// a site nothing, then a freed favorite's preview from its site. `fresh` lists the folder again
/// instead of trusting a recent listing. Returns `true` when more favorites wait to be asked at
/// once.
async fn previews(db: &Database, fresh: bool) -> Result<bool> {
    let t = Transport::default();
    // A failure here must not keep the folder's thumbnails away; it is returned at the end.
    let local = site_previews(db, &t, "LOCAL", boorus::sites(db)).await;
    if let Some(folder) = sync::connected_folder(db).await? {
        let listing = listing(db, &folder, fresh).await?;
        fetch_thumbnails(db, &folder, &listing).await?;
    }
    let remote = site_previews(db, &t, "REMOTE", boorus::sites(db)).await?;
    Ok(local? || remote)
}

/// Fetches previews apart from moving originals: a long download must not keep gallery tiles
/// blank. Runs until dropped.
async fn fetch_previews(db: Database) {
    let mut fresh = true;
    loop {
        // Previews only change what a tile shows: a failure here must not stop originals moving.
        let more = match previews(&db, fresh).await {
            Ok(more) => more,
            Err(error) => {
                eprintln!("Cannot fetch previews: {error}");
                false
            }
        };
        if more {
            fresh = false;
            continue;
        }
        // A finished sync may have brought thumbnails the last listing does not show.
        fresh = tokio::select! {
            _ = db.originals.previews_wake.notified() => true,
            _ = db.originals.favorite_wake.notified() => false,
            _ = tokio::time::sleep(PERIOD) => false,
        };
    }
}

/// Moves originals and fetches missing previews. Runs until dropped.
pub(crate) async fn watch(db: Database) {
    tokio::join!(move_originals(db.clone()), fetch_previews(db));
}

// ---- Routes ------------------------------------------------------------------------------

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/originals", get(get_settings).put(put_settings))
        .route("/originals/preview", get(preview))
        .route("/files/{id}/keep", get(get_keep).put(put_keep))
        .route("/files/{id}/release", post(release_opened))
        .route("/trash", get(trash))
        .route("/trash/settings", get(get_trash).put(put_trash))
        .route("/trash/empty", post(empty))
        .route("/trash/{sha}/restore", post(restore))
}

async fn get_settings(State(db): State<Database>) -> Result<Json<Value>> {
    let connected = db
        .call(|c| Ok(read_setting(c, "sync.webdav", &Value::Null)?.is_object()))
        .await?;
    let (settings, local_bytes) = db
        .call(|c| {
            let bytes: i64 = c.query_row(
                "SELECT coalesce(sum(size), 0) FROM (SELECT max(f.size_bytes) AS size FROM files f
                 JOIN library_folders lf ON lf.id = f.folder_id WHERE f.location_type = 'LOCAL' GROUP BY f.sha256)",
                [],
                |r| r.get(0),
            )?;
            Ok((settings(c)?, bytes))
        })
        .await?;
    let status = db
        .originals
        .status
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let status = if status.is_null() { json!({}) } else { status };
    Ok(Json(json!({
        "upload": settings.upload,
        "keepAll": settings.keep_all,
        "defaultKeepAll": DEFAULT_KEEP_ALL,
        "folderConnected": connected,
        "localBytes": local_bytes,
        "status": status,
    })))
}

async fn put_settings(State(db): State<Database>, body: axum::body::Bytes) -> Result<Json<Value>> {
    let invalid = || Error::Invalid("Send upload and keepAll as true or false.".into());
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let upload = match body.get("upload") {
        None => None,
        Some(value) => Some(value.as_bool().ok_or_else(invalid)?),
    };
    let keep_all = match body.get("keepAll") {
        None => None,
        Some(value) => Some(value.as_bool().ok_or_else(invalid)?),
    };
    db.call(move |c| {
        let current = settings(c)?;
        write_setting(
            c,
            SETTINGS_KEY,
            &json!({
                "upload": upload.unwrap_or(current.upload),
                "keepAll": keep_all.unwrap_or(current.keep_all),
            }),
        )
    })
    .await?;
    db.originals
        .failed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clear();
    db.originals.wake.notify_one();
    get_settings(State(db)).await
}

/// What `keepAll` would download, and at most what it would free on this device.
async fn preview(
    State(db): State<Database>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let keeps = match query.get("keepAll").map(String::as_str) {
        Some("true") => "1",
        Some("false") => KEPT,
        _ => return Err(Error::Invalid("keepAll must be true or false.".into())),
    };
    let (download, free) = db
        .call(move |c| {
            let count = |location: &str, kept: bool| -> Result<(i64, i64)> {
                let condition = if kept { keeps.to_owned() } else { format!("NOT ({keeps})") };
                Ok(c.query_row(
                    &format!("SELECT count(*), coalesce(sum(size), 0) FROM (SELECT max(f.size_bytes) AS size FROM files f
                     JOIN library_folders lf ON lf.id = f.folder_id
                     WHERE f.location_type = ?1 AND f.sha256 NOT IN (SELECT sha256 FROM trash) AND {condition} GROUP BY f.sha256)"),
                    [location],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            };
            Ok((count("REMOTE", true)?, count("LOCAL", false)?))
        })
        .await?;
    Ok(Json(json!({
        "download": {"files": download.0, "bytes": download.1},
        "free": {"files": free.0, "bytes": free.1},
    })))
}

/// Deletes from this device the originals that have a copy elsewhere: in the sync folder, or
/// on a booru for a booru favorite. Files kept by hand and files opened lately stay. The files
/// stay in the library as missing on this device.
async fn free_space(db: &Database, listing: &Listing) -> Result<()> {
    free_space_of(db, listing, None).await
}

/// `free_space` limited to the file with this SHA-256 when one is given.
async fn free_space_of(db: &Database, listing: &Listing, only: Option<&str>) -> Result<()> {
    let only = only.map(str::to_owned);
    let rows: Vec<(String, String, String, String, bool)> = db
        .call(move |c| {
            let mut s = c.prepare(&format!(
                "SELECT f.id, f.sha256, f.path, lf.path,
                   EXISTS(SELECT 1 FROM favorite_items fav WHERE fav.user_id = lf.user_id AND fav.file_path = f.path)
                 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                 WHERE f.location_type = 'LOCAL' AND NOT ({KEPT})
                   AND (?1 IS NULL OR f.sha256 = ?1)
                   AND NOT EXISTS(SELECT 1 FROM files r WHERE r.sha256 = f.sha256 AND r.location_type = 'REMOTE')"
            ))?;
            let rows = s
                .query_map([only], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let recent: HashSet<String> = {
        let mut opened = db
            .originals
            .opened
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        opened.retain(|_, at| at.elapsed() < OPEN_GRACE);
        opened.keys().cloned().collect()
    };
    // Two copies of the same content on this device: one stays, so no two rows share a remote path.
    let mut freed = HashSet::new();
    for (id, sha, path, root, favorite) in rows {
        let copied = favorite || listing.media.contains_key(&sha);
        if !copied || recent.contains(&id) || !freed.insert(sha.clone()) {
            continue;
        }
        // A scan that started after the caller checked would read this row before it moves.
        let Ok(_freeing) = db.scan.lock.try_write() else {
            return Ok(());
        };
        // Its folder is gone or was replaced; the next scan sorts this file out.
        let Ok(local) = db
            .library()
            .resolve_file(Path::new(&root), Path::new(&path))
        else {
            continue;
        };
        // The row moves to the synced copy before the file goes, so a scan never sees a LOCAL
        // row without its file. A file left behind by a failed removal is claimed again.
        db.call(move |c| {
            let tx = c.transaction()?;
            let (folder, directory) = synced_folder(&tx)?;
            let remote = directory.join(&sha).to_string_lossy().into_owned();
            tx.execute(
                &format!("UPDATE files SET folder_id = ?2, path = ?3, location_type = 'REMOTE', updated_at = {NOW} WHERE id = ?1"),
                params![id, folder, remote],
            )?;
            tx.execute(
                "UPDATE favorite_items SET file_path = ?2 WHERE user_id = ?3 AND file_path = ?1",
                params![path, remote, OWNER_ID],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        match tokio::fs::remove_file(&local).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn get_keep(
    State(db): State<Database>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Value>> {
    let (kept, location) = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM kept_files k WHERE k.sha256 = f.sha256), f.location_type FROM files f WHERE f.id = ?1",
                [id],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?)
        })
        .await?
        .ok_or_else(|| Error::Invalid("File not found.".into()))?;
    Ok(Json(json!({"kept": kept, "locationType": location})))
}

/// Keeps a file on this device whatever the setting, downloading it when it is missing, or lets
/// the setting decide again. A file that this call downloaded leaves the device again when it
/// is no longer kept, as long as another copy exists; one that was already here stays until the
/// next clean-up.
async fn put_keep(
    State(db): State<Database>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let keep = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|body| body["kept"].as_bool())
        .ok_or_else(|| Error::Invalid("Send kept as true or false.".into()))?;
    let lookup = id.clone();
    let opened_download = db
        .originals
        .downloaded_by_opening
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    let found = db
        .call(move |c| {
            let Some((sha, location)) = c
                .query_row(
                    "SELECT sha256, location_type FROM files WHERE id = ?1",
                    [&lookup],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            else {
                return Ok(None);
            };
            if keep {
                c.execute(
                    "INSERT OR IGNORE INTO kept_files (sha256, downloaded) VALUES (?1, ?2)",
                    params![sha, location == "REMOTE" || opened_download],
                )?;
                return Ok(Some((sha, false)));
            }
            let downloaded = c
                .query_row(
                    "SELECT downloaded FROM kept_files WHERE sha256 = ?1",
                    [&sha],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false);
            c.execute("DELETE FROM kept_files WHERE sha256 = ?1", [&sha])?;
            Ok(Some((sha, downloaded)))
        })
        .await?;
    let Some((sha, downloaded)) = found else {
        return Err(Error::Invalid("File not found.".into()));
    };
    if keep {
        fetch(&db, &id).await?;
    } else {
        // Keeping it downloaded it, which counts as opening it: without this it would stay a day.
        db.originals.release(&id);
        let keeps_all = db.call(|c| Ok(settings(c)?.keep_all)).await?;
        if downloaded && !keeps_all {
            free_unused(&db, &sha).await?;
        }
        db.originals.wake.notify_one();
    }
    get_keep(State(db), axum::extract::Path(id)).await
}

/// Frees the original with this SHA-256 when another copy exists and nothing keeps it here.
/// A running scan may be finding originals right now, so it waits for the next clean-up.
async fn free_unused(db: &Database, sha: &str) -> Result<()> {
    if db.scan.running.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let lookup = sha.to_owned();
    let favorite = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM files f JOIN favorite_items fav ON fav.file_path = f.path
                   WHERE f.sha256 = ?1 AND f.location_type = 'LOCAL' AND fav.user_id = ?2)",
                params![lookup, OWNER_ID],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .await?;
    // A favorite's other copy is on its booru. Asking the folder too would hold the favorites
    // sync, and the openings that wait for it, while the folder cannot be reached.
    let folder = if favorite {
        None
    } else {
        sync::connected_folder(db).await?
    };
    let listing = match folder {
        Some(folder) => listing(db, &folder, false).await?,
        None => Arc::new(Listing::default()),
    };
    free_space_of(db, &listing, Some(sha)).await
}

async fn sha_of(db: &Database, file_id: &str) -> Result<Option<String>> {
    let lookup = file_id.to_owned();
    db.call(move |c| {
        Ok(
            c.query_row("SELECT sha256 FROM files WHERE id = ?1", [lookup], |r| {
                r.get::<_, String>(0)
            })
            .optional()?,
        )
    })
    .await
}

/// A favorite the account sync just downloaded leaves the device again unless the device keeps
/// every file: the download gave it its identity and thumbnail, and the booru has the original.
pub(crate) async fn free_imported_favorite(db: &Database, file_id: &str) -> Result<()> {
    if db.call(|c| settings(c)).await?.keep_all {
        return Ok(());
    }
    let sha = sha_of(db, file_id).await?;
    match sha {
        Some(sha) => free_unused(db, &sha).await,
        None => Ok(()),
    }
}

/// The person closed the file. An original that opening it downloaded leaves the device again,
/// unless it is kept or the device keeps every file; one that was here before stays.
async fn release_opened(
    State(db): State<Database>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::http::StatusCode> {
    let downloaded = db
        .originals
        .downloaded_by_opening
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    if !downloaded {
        // A file that was here before keeps the grace of its last opening.
        return Ok(axum::http::StatusCode::NO_CONTENT);
    }
    db.originals.release(&id);
    let sha = sha_of(&db, &id).await?;
    let keeps_all = db.call(|c| Ok(settings(c)?.keep_all)).await?;
    if let Some(sha) = sha.filter(|_| !keeps_all) {
        free_unused(&db, &sha).await?;
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn trash(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| {
        let mut s = c.prepare(&format!(
            "SELECT f.*, NULL AS vote_score, NULL AS next_vote_at, '[]' AS favorite_providers, 0 AS has_relations, 0 AS provider_gif,
               t.trashed_at, strftime('%Y-%m-%dT%H:%M:%fZ', t.trashed_at, '+{TRASH_DAYS} days') AS purge_at
             FROM trash t JOIN files f ON f.id = (SELECT id FROM files WHERE sha256 = t.sha256 ORDER BY location_type, created_at LIMIT 1)
             ORDER BY t.trashed_at DESC"
        ))?;
        let files = s
            .query_map([], |r| {
                let mut file = crate::files::file_json(r)?;
                file["trashedAt"] = json!(r.get::<_, String>("trashed_at")?);
                file["purgeAt"] = json!(r.get::<_, String>("purge_at")?);
                Ok(file)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Json(json!({"files": files, "days": TRASH_DAYS})))
    })
    .await
}

async fn get_trash(State(db): State<Database>) -> Result<Json<Value>> {
    let enabled = db
        .call(|c| read_setting(c, TRASH_KEY, &json!(true)))
        .await?
        .as_bool()
        != Some(false);
    Ok(Json(json!({"enabled": enabled, "days": TRASH_DAYS})))
}

async fn put_trash(State(db): State<Database>, body: axum::body::Bytes) -> Result<Json<Value>> {
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| Error::Invalid("Send enabled as true or false.".into()))?;
    let enabled = body["enabled"]
        .as_bool()
        .ok_or_else(|| Error::Invalid("Send enabled as true or false.".into()))?;
    db.call(move |c| write_setting(c, TRASH_KEY, &json!(enabled)))
        .await?;
    get_trash(State(db)).await
}

async fn restore(State(db): State<Database>, UrlPath(sha): UrlPath<String>) -> Result<Json<Value>> {
    let restored = db
        .call(move |c| {
            Ok(c.execute(
                &format!(
                    "DELETE FROM trash WHERE sha256 = ?1 AND trashed_at > {}",
                    purge_before()
                ),
                [sha],
            )?)
        })
        .await?;
    if restored == 0 {
        return Err(Error::Invalid(
            "This file is no longer in the trash: it was deleted for good.".into(),
        ));
    }
    Ok(Json(json!({"status": "restored"})))
}

async fn empty(State(db): State<Database>) -> Result<Json<Value>> {
    let at = purge_before();
    db.call(move |c| {
        c.execute(
            &format!("UPDATE trash SET trashed_at = {at} WHERE trashed_at > {at}"),
            [],
        )?;
        Ok(())
    })
    .await?;
    let folder = sync::connected_folder(&db).await?;
    purge(&db, folder.as_ref()).await?;
    Ok(Json(json!({"status": "emptied"})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::booru_http::allows_local_sites;

    /// `REMOTE_MOTION` is shared by the whole test binary; tests that take its permits run one
    /// at a time so they never see each other's.
    static MOTION_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn a_middle_frame_thumbnail_replaces_an_old_one_and_never_the_reverse() {
        let old = "abc.jpg".to_owned();
        let middle = "abc-middle.jpg".to_owned();
        assert!(replaces_thumbnail(&middle, Some(&old)));
        assert!(!replaces_thumbnail(&old, Some(&middle)));
        assert!(!replaces_thumbnail(&old, Some(&old)));
        assert!(replaces_thumbnail(&old, None));
        let picked = "abc-picked.jpg".to_owned();
        assert!(replaces_thumbnail(&picked, Some(&middle)));
        assert!(!replaces_thumbnail(&middle, Some(&picked)));
        assert_eq!(thumbnail_suffix("abc-middle.jpg", 3), Some("-middle.jpg"));
        let sha = "a".repeat(64);
        let listed = by_hash(vec![format!("{sha}-middle.jpg"), format!("{sha}.jpg")]);
        assert_eq!(listed[&sha], format!("{sha}-middle.jpg"));
    }

    #[test]
    fn a_gif_poster_replaces_a_still_preview_so_the_tile_can_animate() {
        let motion = format!("abc{}", media::MOTION_POSTER_SUFFIX);
        // A booru's still preview, or one from an older version, came first.
        for still in ["abc.jpg", "abc-crop.jpg"] {
            assert!(
                replaces_thumbnail(&motion, Some(&still.to_owned())),
                "{still}"
            );
            assert!(!replaces_thumbnail(still, Some(&motion)), "{still}");
        }
        assert!(!replaces_thumbnail(&motion, Some(&motion)));
    }

    #[tokio::test]
    async fn a_middle_frame_thumbnail_reaches_the_folder_and_the_other_devices() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        choose(&a, json!({"upload": true, "keepAll": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        let sha = a.value("SELECT sha256 FROM files").await.unwrap();
        let b = Device::open(&url, &[]).await;
        choose(&b, json!({"keepAll": false})).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        // The folder listing shows the original, so the file record applies.
        b.sync(Trigger::Full).await;
        previews(&b.db, true).await.unwrap();
        let old_on_b = b.value("SELECT thumb_path FROM files").await.unwrap();
        assert!(
            old_on_b.ends_with(&format!("{}.jpg", &sha[..12])),
            "{old_on_b}"
        );

        // Device A makes its thumbnail again under the middle-frame rule.
        let old_on_a = a.value("SELECT thumb_path FROM files").await.unwrap();
        let middle = old_on_a.replace(".jpg", media::MIDDLE_THUMB_SUFFIX);
        std::fs::rename(&old_on_a, &middle).unwrap();
        a.sql(&format!("UPDATE files SET thumb_path = '{middle}'"))
            .await;
        forget_listing(&a.db);
        pass(&a.db).await.unwrap();
        let thumbs: Vec<String> = dav
            .files()
            .into_keys()
            .filter(|path| path.starts_with("/dav/GoonCave/thumbnails/") && !path.ends_with('/'))
            .collect();
        assert_eq!(
            thumbs,
            [format!("/dav/GoonCave/thumbnails/{sha}-middle.jpg")],
            "the old thumbnail leaves the folder"
        );

        pass(&b.db).await.unwrap();
        previews(&b.db, true).await.unwrap();
        let new_on_b = b.value("SELECT thumb_path FROM files").await.unwrap();
        assert!(new_on_b.ends_with(media::MIDDLE_THUMB_SUFFIX), "{new_on_b}");
        assert!(Path::new(&new_on_b).is_file());
        assert!(!Path::new(&old_on_b).exists(), "the old one is deleted");
    }

    #[tokio::test]
    async fn a_freed_favorite_video_says_when_its_site_is_not_answering() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/posts/{id}",
            get(|| async { axum::http::StatusCode::SERVICE_UNAVAILABLE }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (seeded, sha) = (base.clone(), "b".repeat(64));
        let row = sha.clone();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            let (folder, directory) = synced_folder(c)?;
            let path = directory.join(&row).to_string_lossy().into_owned();
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,?2,'REMOTE',?3,1,{NOW},?1,'VIDEO',{NOW},{NOW})"), params![row, folder, path])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8',?2,{NOW},{NOW})"), params![OWNER_ID, path])?;
            Ok(())
        })
        .await
        .unwrap();
        let sites = vec![boorus::site(&db, "fixture".into()).await.unwrap().unwrap()];
        let more = site_previews(
            &db,
            &Transport {
                allow_loopback: true,
            },
            "REMOTE",
            async { Ok(sites) },
        )
        .await
        .unwrap();
        server.abort();
        assert!(!more, "one favorite waits: nothing to ask again at once");
        let problem = preview_problem(&sha).unwrap();
        assert!(
            problem.contains(
                "Fixture did not give the preview: The site is offline or under maintenance"
            ),
            "{problem}"
        );
    }

    #[tokio::test]
    async fn previews_ask_again_at_once_while_untried_favorites_wait() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/posts/{id}",
            get(|| async { axum::http::StatusCode::NOT_FOUND }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let seeded = base.clone();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            let (folder, directory) = synced_folder(c)?;
            for i in 0..SITE_PREVIEWS_PER_BATCH + 1 {
                let sha = format!("{:064x}", 0xd00d_0000_u64 + i as u64);
                let path = directory.join(&sha).to_string_lossy().into_owned();
                let remote_id = (100 + i).to_string();
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,?2,'REMOTE',?3,1,{NOW},?1,'IMAGE',{NOW},{NOW})"), params![sha, folder, path])?;
                c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, remote_id, path])?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
        let first = site_previews(
            &db,
            &Transport {
                allow_loopback: true,
            },
            "REMOTE",
            async { Ok(vec![site]) },
        )
        .await
        .unwrap();
        let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
        let second = site_previews(
            &db,
            &Transport {
                allow_loopback: true,
            },
            "REMOTE",
            async { Ok(vec![site]) },
        )
        .await
        .unwrap();
        server.abort();
        assert!(first, "the first batch leaves untried favorites waiting");
        assert!(!second, "the second batch has nothing left to ask at once");
    }

    #[tokio::test]
    async fn a_sites_preview_becomes_a_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let picture = dir.path().join("sample.png");
        image::RgbImage::from_pixel(40, 30, image::Rgb([0, 0, 255]))
            .save(&picture)
            .unwrap();
        let png = std::fs::read(&picture).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/sample.png",
            get(move || async move { ([("content-type", "image/png")], png) }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let seeded = base.clone();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            Ok(())
        })
        .await
        .unwrap();
        let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
        let made = preview_thumbnail(
            &Transport {
                allow_loopback: true,
            },
            &site,
            &format!("{base}/sample.png"),
            dir.path(),
            &"a".repeat(64),
        )
        .await
        .unwrap();
        server.abort();
        assert!(made.exists());
    }
    use crate::sync::{
        tests::{fixtures, serve, Device},
        Trigger,
    };

    async fn choose(device: &Device, value: Value) {
        device
            .db
            .call(move |c| write_setting(c, SETTINGS_KEY, &value))
            .await
            .unwrap();
    }

    async fn count(device: &Device, query: &str) -> String {
        device.value(query).await.unwrap_or_default()
    }

    fn folder_snapshot(dav: &crate::sync::tests::Dav) -> String {
        use std::io::Read;
        let (bytes, _) = dav.files()["/dav/GoonCave/library.json.gz"].clone();
        let mut text = String::new();
        flate2::read::GzDecoder::new(bytes.as_slice())
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    #[tokio::test]
    async fn a_file_deleted_from_disk_does_not_stop_the_other_uploads() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("gone.png", &files.first), ("kept.png", &files.second)],
        )
        .await;
        let (root, path) = (
            a.value("SELECT folders.path FROM files f JOIN folders ON folders.id = f.folder_id WHERE f.path LIKE '%gone.png'").await.unwrap(),
            a.value("SELECT path FROM files WHERE path LIKE '%gone.png'").await.unwrap(),
        );
        std::fs::remove_file(
            a.db.library()
                .resolve_file(Path::new(&root), Path::new(&path))
                .unwrap(),
        )
        .unwrap();
        let gone = a
            .value("SELECT sha256 FROM files WHERE path LIKE '%gone.png'")
            .await
            .unwrap();
        let kept = a
            .value("SELECT sha256 FROM files WHERE path LIKE '%kept.png'")
            .await
            .unwrap();
        choose(&a, json!({"upload": true})).await;

        pass(&a.db).await.unwrap();

        assert!(
            dav.files().keys().any(|key| key.contains(&kept)),
            "the other file reached the folder"
        );
        assert!(
            !dav.files().keys().any(|key| key.contains(&gone)),
            "nothing of the deleted file reached the folder"
        );
    }

    #[tokio::test]
    async fn a_file_the_folder_refuses_does_not_stop_the_others() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        let refused = a.value("SELECT MIN(sha256) FROM files").await.unwrap();
        let other = a.value("SELECT MAX(sha256) FROM files").await.unwrap();
        dav.refuse(&refused);
        choose(&a, json!({"upload": true, "keepAll": false})).await;

        pass(&a.db).await.unwrap_err();
        pass(&a.db).await.unwrap_err();

        assert!(
            dav.files().keys().any(|key| key.contains(&other)),
            "the other file reached the folder"
        );
        assert_eq!(
            a.value("SELECT sha256 FROM files WHERE location_type = 'REMOTE'")
                .await
                .as_deref(),
            Some(other.as_str()),
            "only the uploaded file left this device"
        );
    }

    #[tokio::test]
    async fn an_upload_that_fails_in_a_missing_folder_does_not_stop_the_others() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        let gone = a.value("SELECT MIN(sha256) FROM files").await.unwrap();
        let other = a.value("SELECT MAX(sha256) FROM files").await.unwrap();
        a.sql(&format!(
            "UPDATE files SET path = 'deleted/one.png' WHERE sha256 = '{gone}'"
        ))
        .await;
        choose(&a, json!({"upload": true, "keepAll": false})).await;

        pass(&a.db).await.unwrap();

        assert!(dav.files().keys().any(|key| key.contains(&other)));
        assert!(
            !dav.files().keys().any(|key| key.contains(&gone)),
            "nothing was uploaded for the missing file"
        );
    }

    #[tokio::test]
    async fn a_thumbnail_the_folder_refuses_does_not_stop_the_others() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        choose(&a, json!({"upload": true, "keepAll": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        let b = Device::open(&url, &[]).await;
        choose(&b, json!({"keepAll": false})).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        let refused = b.value("SELECT MIN(sha256) FROM files").await.unwrap();
        dav.refuse(&format!("thumbnails/{refused}"));

        // The first failure may come before the others were tried.
        let _ = previews(&b.db, true).await;
        previews(&b.db, true)
            .await
            .expect("sites are asked for what the folder does not give");

        assert_eq!(
            count(
                &b,
                &format!(
                    "SELECT CAST(count(*) AS TEXT) FROM files WHERE sha256 <> '{refused}' AND thumb_path IS NOT NULL"
                )
            )
            .await,
            "1"
        );
    }

    #[tokio::test]
    async fn a_provider_only_gif_animates_from_an_existing_still_poster() {
        let _turns = MOTION_TESTS.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let gif = dir.path().join("loop.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(32, 32, image::Rgba(color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                ))
                .unwrap();
        }
        drop(encoder);
        let sha = library::sha256_of(&gif).unwrap();
        let bytes = std::fs::read(&gif).unwrap();
        let size = i64::try_from(bytes.len()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/loop.GIF",
            get(move || async move { ([(axum::http::header::CONTENT_TYPE, "image/gif")], bytes) }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let poster = db.library().thumbnails.join(format!("{}.jpg", &sha[..12]));
        let video = poster.with_file_name(
            media::cached_motion_name(poster.file_name().unwrap().to_str().unwrap()).unwrap(),
        );
        std::fs::create_dir_all(&db.library().thumbnails).unwrap();
        std::fs::write(&poster, b"existing still poster").unwrap();
        let stored = poster.to_string_lossy().into_owned();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','https://fixture.example','fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), [OWNER_ID])?;
            let (folder, directory) = synced_folder(c)?;
            let path = directory.join(&sha).to_string_lossy().into_owned();
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,thumb_path,created_at,updated_at) VALUES (?1,?2,'REMOTE',?3,?4,{NOW},?1,'IMAGE',?5,{NOW},{NOW})"), params![sha, folder, path, size, stored])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,file_url,created_at,updated_at) VALUES (?1,'fixture','8',?2,?3,{NOW},{NOW})"), params![OWNER_ID, path, format!("{base}/loop.GIF?download=1")])?;
            Ok(())
        }).await.unwrap();
        use tower::ServiceExt;
        let response = crate::files::routes()
            .with_state(db.clone())
            .oneshot(
                axum::http::Request::get("/files")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(response.status().is_success());
        let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        let gallery: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(gallery["files"][0]["providerGif"], true);
        let made = make_remote_motion(
            &db,
            &poster,
            &video,
            &Transport {
                allow_loopback: true,
            },
        )
        .await
        .unwrap();
        server.abort();
        assert!(made && video.is_file());
        assert_eq!(std::fs::read(&poster).unwrap(), b"existing still poster");
        db.call(|c| {
            let (location, path): (String, String) =
                c.query_row("SELECT location_type, path FROM files", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
            assert_eq!(location, "REMOTE");
            assert!(!Path::new(&path).exists());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_gif_on_another_device_gets_its_animated_tile_from_the_folder() {
        let _turns = MOTION_TESTS.lock().await;
        let (url, _dav) = serve().await;
        let source = tempfile::tempdir().unwrap();
        let gif = source.path().join("loop.gif");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=10:duration=1",
            ])
            .arg(&gif)
            .status()
            .unwrap();
        assert!(made.success());
        let a = Device::open(&url, &[("loop.gif", &gif)]).await;
        choose(&a, json!({"upload": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        let b = Device::open(&url, &[]).await;
        choose(&b, json!({"keepAll": false})).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        previews(&b.db, true).await.unwrap();
        let poster = PathBuf::from(b.value("SELECT thumb_path FROM files").await.unwrap());
        let name = poster.file_name().unwrap().to_str().unwrap();
        assert!(name.ends_with(media::MOTION_POSTER_SUFFIX), "{name}");
        let video = poster.with_file_name(media::motion_thumbnail_name(name).unwrap());
        assert!(!video.exists(), "the folder carries only the poster");

        // A tile scrolled past cancels its request: queued or midway, it makes nothing and
        // frees its turn for the tiles in view.
        let busy: Vec<_> = (0..2)
            .map(|_| REMOTE_MOTION.try_acquire().unwrap())
            .collect();
        let queued = tokio::time::timeout(
            Duration::from_millis(200),
            remote_motion(&b.db, &poster, &video),
        )
        .await;
        assert!(queued.is_err(), "the request waited for its turn");
        drop(busy);
        let abandoned = tokio::time::timeout(
            Duration::from_millis(1),
            remote_motion(&b.db, &poster, &video),
        )
        .await;
        assert!(abandoned.is_err(), "the request was abandoned midway");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!video.exists(), "a scrolled-past tile made its video");
        assert_eq!(
            REMOTE_MOTION.available_permits(),
            2,
            "a cancelled tile kept its turn"
        );

        assert!(remote_motion(&b.db, &poster, &video).await.unwrap());
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE"),
            "the original is not kept"
        );

        // Opening the GIF shows it without converting it first; its tile converts the copy that
        // is now on the device.
        std::fs::remove_file(&video).unwrap();
        let id = b.value("SELECT id FROM files").await.unwrap();
        fetch(&b.db, &id).await.unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("LOCAL")
        );
        assert!(!video.exists(), "opening waited for the tile's video");
        assert_eq!(
            b.value("SELECT thumb_path FROM files").await.as_deref(),
            poster.to_str(),
            "the tile can still animate"
        );
        assert!(remote_motion(&b.db, &poster, &video).await.unwrap());
        assert!(video.is_file());
    }

    #[tokio::test]
    async fn a_file_that_is_not_synced_leaves_no_trace_until_its_original_is_uploaded() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open_unshared(&url, &[("private.png", &files.first)]).await;
        let sha = a.value("SELECT sha256 FROM files").await.unwrap();
        a.sql(&format!(
            "INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, 1, {NOW} FROM files"
        ))
        .await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        a.sync(Trigger::Full).await;
        assert!(
            !folder_snapshot(&dav).contains(&sha),
            "neither the file nor its vote reaches the folder"
        );

        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        assert_eq!(
            count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
            "0"
        );

        choose(&a, json!({"upload": true})).await;
        pass(&a.db).await.unwrap();
        a.sync(Trigger::Full).await;
        assert!(folder_snapshot(&dav).contains(&sha));

        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        previews(&b.db, true).await.unwrap();
        let thumb = b.value("SELECT thumb_path FROM files").await.unwrap();
        assert!(Path::new(&thumb).is_file(), "it shows with its thumbnail");
        assert_eq!(
            b.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("1")
        );
    }

    #[tokio::test]
    async fn a_booru_favorite_shares_its_records_with_upload_off() {
        let (url, _dav) = serve().await;
        let files = fixtures();
        let a = Device::open_unshared(
            &url,
            &[("liked.png", &files.first), ("shared.png", &files.second)],
        )
        .await;
        a.sql("INSERT INTO sync_folder_originals SELECT sha256 FROM files WHERE path LIKE '%shared.png'")
            .await;
        a.sql(&format!(
            "INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at)
               VALUES ('fixture','{OWNER_ID}','Fixture','e621','https://booru.example',0,1,0,0,{NOW},{NOW})"
        ))
        .await;
        a.sync(Trigger::Full).await;
        let file_records = "SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE kind = 'file'";
        assert_eq!(count(&a, file_records).await, "1", "only the shared file");

        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
               SELECT '{OWNER_ID}', 'fixture', '1', path, {NOW}, {NOW} FROM files WHERE path LIKE '%liked.png'"
        ))
        .await;
        a.sync(Trigger::Change).await;
        assert_eq!(
            count(&a, file_records).await,
            "2",
            "becoming a favorite shares the file"
        );

        let liked = a
            .value("SELECT sha256 FROM files WHERE path LIKE '%liked.png'")
            .await
            .unwrap();
        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value(&format!(
                "SELECT location_type FROM files WHERE sha256 = '{liked}'"
            ))
            .await
            .as_deref(),
            Some("REMOTE"),
            "the booru has the original, so the file shows"
        );
    }

    #[tokio::test]
    async fn a_file_whose_original_no_device_can_give_leaves_the_gallery_until_it_can() {
        let (url, _dav) = serve().await;
        let files = fixtures();
        // An older app shares the records of a file it never uploads.
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        a.sync(Trigger::Full).await;
        let sha = a.value("SELECT sha256 FROM files").await.unwrap();

        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
            "0"
        );

        // A row an older version made before this check stays only while the folder lists it.
        b.sql(&format!(
            "INSERT INTO sync_folder_originals VALUES ('{sha}')"
        ))
        .await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
        // A favorite synced from a device that had no file names no hash.
        b.sql(
            r#"INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
                 VALUES ('favorite', '["fixture","2"]', '{"createdAt":"2026-01-01T00:00:00.000Z"}',
                         '2026-01-01T00:00:00.000Z', 1)"#,
        )
        .await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        assert_eq!(
            count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
            "0"
        );
        a.sync(Trigger::Full).await;
        assert_eq!(
            a.value("SELECT CAST(data IS NOT NULL AS TEXT) FROM sync_records WHERE kind = 'file'")
                .await
                .as_deref(),
            Some("1"),
            "leaving the gallery is not a deletion"
        );

        choose(&a, json!({"upload": true})).await;
        pass(&a.db).await.unwrap();
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
    }

    #[tokio::test]
    async fn a_file_from_another_device_shows_then_opens_from_the_sync_folder() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        choose(&a, json!({"upload": true, "keepAll": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        let sha = a.value("SELECT sha256 FROM files").await.unwrap();
        let stored = dav.files();
        assert_eq!(
            stored[&format!("/dav/GoonCave/media/{sha}.png")].0,
            std::fs::read(&files.first).unwrap()
        );
        assert!(
            stored
                .keys()
                .any(|path| path.starts_with(&format!("/dav/GoonCave/thumbnails/{sha}"))),
            "{:?}",
            stored.keys()
        );

        let b = Device::open(&url, &[]).await;
        choose(&b, json!({"keepAll": false})).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        // The folder listing shows the original, so the file record applies.
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE"),
            "Keep nothing downloads nothing in the background"
        );
        previews(&b.db, true).await.unwrap();
        let thumb = b.value("SELECT thumb_path FROM files").await.unwrap();
        assert!(
            Path::new(&thumb).is_file(),
            "the thumbnail comes from the folder"
        );

        let id = b.value("SELECT id FROM files").await.unwrap();
        fetch(&b.db, &id).await.unwrap();
        let path = b
            .value("SELECT path FROM files WHERE location_type = 'LOCAL'")
            .await
            .unwrap();
        assert!(path.ends_with(&format!("{SYNCED_DIR}/{sha}.png")), "{path}");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            std::fs::read(&files.first).unwrap()
        );
        assert_eq!(
            count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
            "1"
        );
    }

    /// A server that takes connections and never answers, like a folder that cannot be reached.
    async fn silent() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/dav", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
            }
        });
        url
    }

    /// Makes the only file of `device` a favorite of post 7 on a local site, which serves
    /// `picture`, or answers that the post is gone. With `removed`, the person removes the
    /// favorite while the picture downloads.
    async fn favorite_of_a_local_site(device: &Device, picture: Option<Vec<u8>>, removed: bool) {
        let db = device.db.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = match picture {
            Some(bytes) => {
                let post = json!({"post": {"id": 7, "file": {"url": format!("{base}/file.png"), "ext": "png"}, "tags": {}}});
                Router::new()
                    .route("/posts/{id}", get(move || async move { Json(post) }))
                    .route(
                        "/file.png",
                        get(move || async move {
                            if removed {
                                let writes = db.favorites.writes.lock();
                                let _writes = tokio::time::timeout(Duration::from_secs(5), writes)
                                    .await
                                    .expect("the download kept the favorites waiting");
                                db.call(|c| Ok(c.execute("DELETE FROM favorite_items", [])?))
                                    .await
                                    .unwrap();
                            }
                            bytes
                        }),
                    )
            }
            None => Router::new(),
        };
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        device
            .sql(&format!(
                "INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at)
                   VALUES ('fixture','{OWNER_ID}','Fixture','e621','{base}','fake-user','fake-key',0,1,0,0,{NOW},{NOW});
                 INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at)
                   SELECT '{OWNER_ID}','fixture','7',path,{NOW},{NOW} FROM files"
            ))
            .await;
    }

    #[tokio::test]
    async fn a_favorite_opens_from_its_site_while_the_sync_folder_does_not_answer() {
        if !allows_local_sites("originals::tests::a_favorite_opens_from_its_site_while_the_sync_folder_does_not_answer") {
            return;
        }
        let files = fixtures();
        let b = Device::open(&silent().await, &[("one.png", &files.first)]).await;
        favorite_of_a_local_site(&b, Some(std::fs::read(&files.first).unwrap()), false).await;
        let sha = b.value("SELECT sha256 FROM files").await.unwrap();
        let id = b.value("SELECT id FROM files").await.unwrap();
        free_space_of(&b.db, &Listing::default(), Some(&sha))
            .await
            .unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );

        tokio::time::timeout(FOLDER_ANSWER + Duration::from_secs(10), fetch(&b.db, &id))
            .await
            .expect("opening waited for the sync folder")
            .unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("LOCAL")
        );
    }

    #[tokio::test]
    async fn a_favorite_removed_while_its_original_downloads_stays_removed() {
        if !allows_local_sites(
            "originals::tests::a_favorite_removed_while_its_original_downloads_stays_removed",
        ) {
            return;
        }
        let files = fixtures();
        let b = Device::open(&silent().await, &[("one.png", &files.first)]).await;
        let picture = std::fs::read(&files.first).unwrap();
        favorite_of_a_local_site(&b, Some(picture.clone()), true).await;
        let sha = b.value("SELECT sha256 FROM files").await.unwrap();
        let id = b.value("SELECT id FROM files").await.unwrap();
        free_space_of(&b.db, &Listing::default(), Some(&sha))
            .await
            .unwrap();
        b.sql("DELETE FROM sync_folder_originals").await;

        let mut opened = tokio::spawn({
            let (db, id) = (b.db.clone(), id.clone());
            async move { fetch(&db, &id).await }
        });
        // The site is asked first; the silent folder is then asked again without a limit.
        while b
            .value("SELECT remote_id FROM favorite_items")
            .await
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), &mut opened).await;
        // It holds the file until the folder answers.
        opened.abort();
        let left =
            "SELECT location_type || ',' || (SELECT count(*) FROM favorite_items) FROM files";
        assert_eq!(b.value(left).await.as_deref(), Some("REMOTE,0"));

        // The same for a download the system made.
        let part = b.db.library().root.join(format!(".favorite-{sha}.png"));
        std::fs::write(&part, picture).unwrap();
        let key = format!("{FAVORITE_KEY}{sha}:fixture:7");
        transfer_finished(&b.db, &key, Outcome::Done(part.clone())).await;
        assert_eq!(b.value(left).await.as_deref(), Some("REMOTE,0"));
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn a_site_with_a_refused_address_does_not_stop_the_sync_folder() {
        let (url, _dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        choose(&a, json!({"upload": true, "keepAll": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();

        let b = Device::open(&url, &[("one.png", &files.first)]).await;
        favorite_of_a_local_site(&b, None, false).await;
        assert!(boorus::sites(&b.db).await.is_err());
        let sha = b.value("SELECT sha256 FROM files").await.unwrap();
        let id = b.value("SELECT id FROM files").await.unwrap();
        free_space_of(&b.db, &Listing::default(), Some(&sha))
            .await
            .unwrap();

        fetch(&b.db, &id).await.unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("LOCAL")
        );
    }

    #[tokio::test]
    async fn a_favorite_its_site_lost_still_opens_from_a_slow_sync_folder() {
        if !allows_local_sites(
            "originals::tests::a_favorite_its_site_lost_still_opens_from_a_slow_sync_folder",
        ) {
            return;
        }
        let (url, _dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        choose(&a, json!({"upload": true, "keepAll": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();

        // The folder takes longer to answer than a favorite waits for it.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow = format!("http://{}/dav", listener.local_addr().unwrap());
        let target = url
            .trim_start_matches("http://")
            .trim_end_matches("/dav")
            .to_owned();
        tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let target = target.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(FOLDER_ANSWER + Duration::from_secs(1)).await;
                    let mut to = tokio::net::TcpStream::connect(target).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                });
            }
        });
        let b = Device::open(&slow, &[("one.png", &files.first)]).await;
        favorite_of_a_local_site(&b, None, false).await;
        let sha = b.value("SELECT sha256 FROM files").await.unwrap();
        let id = b.value("SELECT id FROM files").await.unwrap();
        free_space_of(&b.db, &Listing::default(), Some(&sha))
            .await
            .unwrap();

        fetch(&b.db, &id).await.unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("LOCAL")
        );
    }

    #[tokio::test]
    async fn a_fetched_original_keeps_the_place_its_file_had_in_the_gallery() {
        let (url, _dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        choose(&a, json!({"upload": true, "keepAll": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();

        let b = Device::open(&url, &[]).await;
        choose(&b, json!({"keepAll": false})).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        // The folder listing shows the original, so the file record applies.
        b.sync(Trigger::Full).await;
        let old = "2020-01-02T03:04:05.678Z";
        b.sql(&format!("UPDATE files SET gallery_at = '{old}'"))
            .await;

        let id = b.value("SELECT id FROM files").await.unwrap();
        fetch(&b.db, &id).await.unwrap();
        assert_eq!(
            b.value("SELECT gallery_at FROM files").await.as_deref(),
            Some(old)
        );

        library::scan(&b.db).await.unwrap();
        assert_eq!(
            b.value("SELECT gallery_at FROM files").await.as_deref(),
            Some(old),
            "the next scan keeps its place"
        );
    }

    #[tokio::test]
    async fn nothing_downloads_while_a_scan_may_still_find_the_originals() {
        let (url, _dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        choose(&a, json!({"upload": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();

        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        b.db.scan
            .running
            .store(true, std::sync::atomic::Ordering::Relaxed);
        pass(&b.db).await.unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );

        b.db.scan
            .running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        pass(&b.db).await.unwrap();
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("LOCAL")
        );
    }

    #[tokio::test]
    async fn keep_everything_downloads_in_the_background_and_refuses_a_damaged_copy() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        choose(&a, json!({"upload": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        let damaged = a
            .value("SELECT sha256 FROM files WHERE path LIKE '%two.png'")
            .await
            .unwrap();
        dav.0
            .lock()
            .unwrap()
            .get_mut(&format!("/dav/GoonCave/media/{damaged}.png"))
            .unwrap()
            .0
            .truncate(10);

        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        // The folder listing shows the original, so the file record applies.
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        assert_eq!(
            b.value(&format!(
                "SELECT location_type FROM files WHERE sha256 = '{damaged}'"
            ))
            .await
            .as_deref(),
            Some("REMOTE"),
            "a damaged copy is not imported"
        );
        assert_eq!(
            b.value(&format!(
                "SELECT location_type FROM files WHERE sha256 <> '{damaged}'"
            ))
            .await
            .as_deref(),
            Some("LOCAL")
        );
        let id = b
            .value(&format!("SELECT id FROM files WHERE sha256 = '{damaged}'"))
            .await
            .unwrap();
        let error = fetch(&b.db, &id).await.unwrap_err().to_string();
        assert!(error.contains("damaged"), "{error}");
    }

    /// A backend that records what the core hands over, like the iPhone's background session.
    #[derive(Default)]
    struct Recorder {
        started: Mutex<Vec<(String, String, PathBuf)>>,
        cancelled: Mutex<Vec<String>>,
    }

    impl Transfers for Recorder {
        fn enqueue(&self, key: &str, url: &str, _: &[(String, String)], destination: &Path) {
            self.started
                .lock()
                .unwrap()
                .push((key.into(), url.into(), destination.into()));
        }

        fn cancel(&self, key: &str) {
            self.cancelled.lock().unwrap().push(key.into());
        }
    }

    /// Two files only the sync folder has, one of them damaged there, on a device that downloads
    /// through `recorder`. Returns the device, the folder, and the good and the damaged SHA-256.
    async fn waiting_downloads(
        recorder: &Arc<Recorder>,
    ) -> (Device, crate::sync::tests::Dav, String, String) {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        choose(&a, json!({"upload": true})).await;
        a.sync(Trigger::Full).await;
        pass(&a.db).await.unwrap();
        let sha = |name: &'static str| {
            let query = format!("SELECT sha256 FROM files WHERE path LIKE '%{name}'");
            let a = &a;
            async move { count(a, &query).await }
        };
        let (good, damaged) = (sha("one.png").await, sha("two.png").await);
        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        // The folder listing shows the original, so the file record applies.
        b.sync(Trigger::Full).await;
        transfers::use_fake(recorder.clone());
        pass(&b.db).await.unwrap();
        (b, dav, good, damaged)
    }

    #[tokio::test]
    async fn the_system_downloads_the_originals_and_the_core_checks_each_file() {
        let recorder = Arc::new(Recorder::default());
        let (b, dav, good, damaged) = waiting_downloads(&recorder).await;
        let started = recorder.started.lock().unwrap().clone();
        assert_eq!(started.len(), 2, "both files go to the system");
        assert_eq!(
            count(
                &b,
                "SELECT CAST(count(*) AS TEXT) FROM files WHERE location_type = 'LOCAL'"
            )
            .await,
            "0",
            "the core downloads nothing itself"
        );
        // Another pass while the system downloads does not queue them again.
        pass(&b.db).await.unwrap();
        assert_eq!(recorder.started.lock().unwrap().len(), 2);

        for (key, url, destination) in started {
            let (sha, name) = if key == format!("folder:{good}") {
                (&good, "good")
            } else {
                assert_eq!(key, format!("folder:{damaged}"));
                (&damaged, "damaged")
            };
            assert!(
                url.ends_with(&format!("/dav/GoonCave/media/{sha}.png")),
                "{url}"
            );
            let mut bytes = dav.files()[&format!("/dav/GoonCave/media/{sha}.png")]
                .0
                .clone();
            if name == "damaged" {
                bytes.truncate(10);
            }
            std::fs::write(&destination, bytes).unwrap();
            transfers::finished(&b.db, &key, Outcome::Done(destination.clone())).await;
            assert!(!destination.exists(), "the part file never stays behind");
        }
        let location = |sha: &str| {
            let query = format!("SELECT location_type FROM files WHERE sha256 = '{sha}'");
            let b = &b;
            async move { b.value(&query).await }
        };
        assert_eq!(location(&good).await.as_deref(), Some("LOCAL"));
        assert_eq!(location(&damaged).await.as_deref(), Some("REMOTE"));
        // A file that failed is not asked again until the app restarts.
        pass(&b.db).await.unwrap();
        assert_eq!(recorder.started.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_download_the_system_still_runs_at_launch_is_not_started_again() {
        let recorder = Arc::new(Recorder::default());
        let (b, _dav, good, damaged) = waiting_downloads(&recorder).await;
        let started = recorder.started.lock().unwrap().clone();
        for key in started {
            transfers::finished(&b.db, &key.0, Outcome::Cancelled).await;
        }
        transfers::pending(&b.db, &[format!("folder:{good}")]);
        pass(&b.db).await.unwrap();
        let started = recorder.started.lock().unwrap().clone();
        assert_eq!(
            started.len(),
            3,
            "only the file the system lost starts again"
        );
        assert_eq!(started[2].0, format!("folder:{damaged}"));
    }

    #[tokio::test]
    async fn a_file_no_longer_kept_is_taken_from_the_system() {
        let recorder = Arc::new(Recorder::default());
        let (b, _dav, ..) = waiting_downloads(&recorder).await;
        choose(&b, json!({"keepAll": false})).await;
        pass(&b.db).await.unwrap();
        assert_eq!(recorder.cancelled.lock().unwrap().len(), 2);
        // The system reports the cancellation: nothing is marked failed or installed.
        let started = recorder.started.lock().unwrap().clone();
        for (key, ..) in started {
            transfers::finished(&b.db, &key, Outcome::Cancelled).await;
        }
        assert!(b.db.originals.failed.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_full_device_stops_the_downloads_and_says_so_until_a_file_fits_again() {
        let recorder = Arc::new(Recorder::default());
        let (b, dav, ..) = waiting_downloads(&recorder).await;
        let started = recorder.started.lock().unwrap().clone();
        for (key, ..) in started {
            transfers::finished(&b.db, &key, Outcome::Full).await;
        }
        // A file the device had no room for is not marked failed, and one file is tried as a probe.
        let error = pass(&b.db).await.unwrap_err().to_string();
        assert!(error.contains("device is full"), "{error}");
        assert!(b.db.originals.failed.lock().unwrap().is_empty());
        let started = recorder.started.lock().unwrap().clone();
        assert_eq!(started.len(), 3, "a single probe after the failure");

        let (probe, _, destination) = started[2].clone();
        let sha = probe.strip_prefix("folder:").unwrap();
        let bytes = dav.files()[&format!("/dav/GoonCave/media/{sha}.png")]
            .0
            .clone();
        std::fs::write(&destination, bytes).unwrap();
        transfers::finished(&b.db, &probe, Outcome::Done(destination)).await;
        pass(&b.db).await.unwrap();
    }

    #[tokio::test]
    async fn deleting_a_favorite_removes_it_from_the_booru_at_once_and_reports_a_refusal() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        // A local address: the core refuses to contact it, standing in for a booru that refuses.
        a.sql(&format!(
            "INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, username, api_key, is_preset, enabled, sort_order, site_reverse_sync_enabled, created_at, updated_at)
             VALUES ('booru', '{OWNER_ID}', 'Booru', 'e621', 'https://127.0.0.1', 'fake-user', 'fake-key', 0, 1, 0, 1, {NOW}, {NOW});
             INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'booru', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        let id = a.value("SELECT id FROM files").await.unwrap();
        assert!(
            delete(&a.db, &id).await.is_err(),
            "the booru is asked now, not when the trash empties"
        );
        assert_eq!(
            count(&a, "SELECT CAST(count(*) AS TEXT) FROM trash").await,
            "0"
        );
        assert_eq!(
            count(&a, "SELECT CAST(count(*) AS TEXT) FROM favorite_items").await,
            "1"
        );
    }

    #[tokio::test]
    async fn a_deleted_file_waits_in_the_trash_on_every_device_then_goes_for_good() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        let b = Device::open(&url, &[("copy.png", &files.first)]).await;
        a.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;
        let visible = "SELECT CAST(count(*) AS TEXT) FROM files WHERE sha256 NOT IN (SELECT sha256 FROM trash)";

        let id = a.value("SELECT id FROM files").await.unwrap();
        assert!(delete(&a.db, &id).await.unwrap());
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            count(&b, visible).await,
            "0",
            "the trash hides it everywhere"
        );
        let copy = b.db.library().root.join("copy.png");
        assert!(copy.is_file(), "the trash keeps the originals");

        let sha = a.value("SELECT sha256 FROM files").await.unwrap();
        b.sql(&format!("DELETE FROM trash WHERE sha256 = '{sha}'"))
            .await;
        b.sync(Trigger::Change).await;
        a.sync(Trigger::Full).await;
        assert_eq!(
            count(&a, visible).await,
            "1",
            "a restore reaches every device"
        );

        assert!(delete(&a.db, &id).await.unwrap());
        a.sql("UPDATE trash SET trashed_at = '2000-01-01T00:00:00.000Z'")
            .await;
        a.sync(Trigger::Change).await;
        pass(&a.db).await.unwrap();
        assert!(!a.db.library().root.join("one.png").exists());
        b.sync(Trigger::Full).await;
        pass(&b.db).await.unwrap();
        assert!(!copy.exists(), "every device deletes its copy");
        b.sync(Trigger::Full).await;
        assert_eq!(
            count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
            "0",
            "a file deleted for good does not come back from records"
        );
        assert!(
            restore(State(a.db.clone()), UrlPath(sha.clone()))
                .await
                .is_err(),
            "a file deleted for good cannot be restored"
        );

        std::fs::copy(&files.first, &copy).unwrap();
        crate::library::scan(&b.db).await.unwrap();
        pass(&b.db).await.unwrap();
        assert!(
            copy.is_file(),
            "a new copy of a deleted file is not deleted again"
        );
        assert_eq!(count(&b, visible).await, "1", "and it shows in the gallery");
    }

    #[tokio::test]
    async fn keeping_nothing_frees_booru_favorites_but_keeps_files_without_a_copy() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("liked.png", &files.first), ("mine.png", &files.second)],
        )
        .await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files WHERE path LIKE '%liked.png'"
        ))
        .await;
        choose(&a, json!({"keepAll": false})).await;
        pass(&a.db).await.unwrap();
        assert!(
            !a.db.library().root.join("liked.png").exists(),
            "the booru keeps a copy"
        );
        assert!(
            a.db.library().root.join("mine.png").exists(),
            "no copy anywhere else"
        );
        assert_eq!(
            a.value("SELECT location_type FROM files f JOIN favorite_items fav ON fav.file_path = f.path").await.as_deref(),
            Some("REMOTE"),
            "the favorite follows the file"
        );
    }

    #[tokio::test]
    async fn the_settings_load_before_the_first_pass_reports_a_status() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        let Json(settings) = get_settings(State(a.db.clone())).await.unwrap();
        assert!(settings["status"].is_object(), "{settings}");
    }

    #[tokio::test]
    async fn a_file_no_longer_kept_leaves_at_the_next_clean_up_even_when_opened() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        choose(&a, json!({"keepAll": false})).await;
        let id = a.value("SELECT id FROM files").await.unwrap();
        a.db.originals.opened(&id);
        let unkeep = put_keep(
            State(a.db.clone()),
            axum::extract::Path(id),
            axum::body::Bytes::from_static(br#"{"kept":false}"#),
        );
        assert!(unkeep.await.is_ok());
        pass(&a.db).await.unwrap();
        assert_eq!(
            a.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
    }

    #[tokio::test]
    async fn a_file_downloaded_by_keeping_it_leaves_at_once_when_no_longer_kept() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        choose(&a, json!({"keepAll": false})).await;
        let id = a.value("SELECT id FROM files").await.unwrap();
        let unkeep = |db: &Database, id: &str| {
            put_keep(
                State(db.clone()),
                axum::extract::Path(id.to_owned()),
                axum::body::Bytes::from_static(br#"{"kept":false}"#),
            )
        };

        a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 0 FROM files")
            .await;
        let Json(answer) = unkeep(&a.db, &id).await.unwrap();
        assert_eq!(
            answer["locationType"], "LOCAL",
            "it was here before it was kept"
        );

        a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 1 FROM files")
            .await;
        let Json(answer) = unkeep(&a.db, &id).await.unwrap();
        assert_eq!(
            answer["locationType"], "REMOTE",
            "this device had to download it"
        );
        assert!(!a.db.library().root.join("liked.png").exists());
    }

    #[tokio::test]
    async fn a_file_that_opening_downloaded_leaves_at_once_when_kept_and_then_no_longer_kept() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        choose(&a, json!({"keepAll": false})).await;
        let id = a.value("SELECT id FROM files").await.unwrap();
        // Opening the file downloaded it: the file is local by the time the button is tapped.
        a.db.originals.opened(&id);
        a.db.originals.downloaded_by_opening(&id);
        let keep = |db: &Database, id: &str, kept: bool| {
            put_keep(
                State(db.clone()),
                axum::extract::Path(id.to_owned()),
                axum::body::Bytes::from(json!({"kept": kept}).to_string()),
            )
        };

        let _ = keep(&a.db, &id, true).await.unwrap();
        let Json(answer) = keep(&a.db, &id, false).await.unwrap();
        assert_eq!(answer["locationType"], "REMOTE");
        assert!(!a.db.library().root.join("liked.png").exists());
    }

    #[tokio::test]
    async fn a_favorite_the_sync_downloaded_leaves_unless_the_device_keeps_every_file() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        let id = a.value("SELECT id FROM files").await.unwrap();

        choose(&a, json!({"keepAll": true})).await;
        free_imported_favorite(&a.db, &id).await.unwrap();
        assert!(a.db.library().root.join("liked.png").exists());

        choose(&a, json!({"keepAll": false})).await;
        a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 0 FROM files")
            .await;
        free_imported_favorite(&a.db, &id).await.unwrap();
        assert!(
            a.db.library().root.join("liked.png").exists(),
            "a file the person keeps stays"
        );

        a.sql("DELETE FROM kept_files").await;
        free_imported_favorite(&a.db, &id).await.unwrap();
        assert!(!a.db.library().root.join("liked.png").exists());
        assert_eq!(
            a.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
    }

    #[tokio::test]
    async fn freeing_a_favorite_does_not_wait_for_the_sync_folder() {
        let files = fixtures();
        let a = Device::open(&silent().await, &[("liked.png", &files.first)]).await;
        favorite_of_a_local_site(&a, None, false).await;
        choose(&a, json!({"keepAll": false})).await;
        let id = a.value("SELECT id FROM files").await.unwrap();

        // The favorites sync frees each new favorite while openings wait for it to finish.
        tokio::time::timeout(Duration::from_secs(10), free_imported_favorite(&a.db, &id))
            .await
            .expect("freeing waited for the sync folder")
            .unwrap();
        assert_eq!(
            a.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
    }

    #[tokio::test]
    async fn a_favorite_stays_on_the_device_while_a_scan_runs() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        choose(&a, json!({"keepAll": false})).await;
        let id = a.value("SELECT id FROM files").await.unwrap();

        let scanning = a.db.scan.lock.read().await;
        free_imported_favorite(&a.db, &id).await.unwrap();
        assert!(a.db.library().root.join("liked.png").exists());
        assert_eq!(
            a.value("SELECT location_type FROM files").await.as_deref(),
            Some("LOCAL")
        );
        drop(scanning);

        free_imported_favorite(&a.db, &id).await.unwrap();
        assert!(!a.db.library().root.join("liked.png").exists());
    }

    #[tokio::test]
    async fn closing_a_file_frees_the_original_that_opening_it_downloaded_unless_kept() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("liked.png", &files.first)]).await;
        a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
        choose(&a, json!({"keepAll": false})).await;
        let id = a.value("SELECT id FROM files").await.unwrap();
        let close = |db: &Database, id: &str| {
            release_opened(State(db.clone()), axum::extract::Path(id.to_owned()))
        };

        a.db.originals.opened(&id);
        close(&a.db, &id).await.unwrap();
        pass(&a.db).await.unwrap();
        assert!(
            a.db.library().root.join("liked.png").exists(),
            "a file that was already here keeps the grace of its last opening"
        );

        a.db.originals.opened(&id);
        a.db.originals.downloaded_by_opening(&id);
        a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 0 FROM files")
            .await;
        close(&a.db, &id).await.unwrap();
        assert!(
            a.db.library().root.join("liked.png").exists(),
            "a kept file stays"
        );

        a.sql("DELETE FROM kept_files").await;
        a.db.originals.opened(&id);
        a.db.originals.downloaded_by_opening(&id);
        close(&a.db, &id).await.unwrap();
        assert!(!a.db.library().root.join("liked.png").exists());
        assert_eq!(
            a.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
    }

    #[tokio::test]
    async fn a_device_that_keeps_nothing_frees_what_the_folder_holds_and_set_aside_records_return()
    {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        a.sync(Trigger::Full).await;
        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        b.sql("DELETE FROM files; UPDATE sync_records SET applied = 2 WHERE kind = 'file'")
            .await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
            "0"
        );

        choose(&a, json!({"upload": true})).await;
        pass(&a.db).await.unwrap();
        assert!(dav.files().keys().any(|path| path.contains("/media/")));
        choose(&b, json!({"keepAll": false})).await;
        pass(&b.db).await.unwrap();
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE"),
            "the folder's original brings the file back"
        );

        choose(&a, json!({"upload": true, "keepAll": false})).await;
        let opened = a.value("SELECT id FROM files").await.unwrap();
        a.db.originals.opened(&opened);
        pass(&a.db).await.unwrap();
        assert!(
            a.db.library().root.join("one.png").exists(),
            "a file just opened stays"
        );
        a.db.originals.opened.lock().unwrap().clear();
        a.sql("INSERT INTO kept_files (sha256) SELECT sha256 FROM files")
            .await;
        pass(&a.db).await.unwrap();
        assert!(
            a.db.library().root.join("one.png").exists(),
            "a file kept by hand stays"
        );
        a.sql("DELETE FROM kept_files").await;
        pass(&a.db).await.unwrap();
        assert!(
            !a.db.library().root.join("one.png").exists(),
            "the folder has it, so it leaves the device"
        );
        assert_eq!(
            a.value("SELECT location_type FROM files").await.as_deref(),
            Some("REMOTE")
        );
    }
}
