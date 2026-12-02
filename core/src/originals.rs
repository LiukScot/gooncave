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

mod motion;
mod previews;
mod queue;
mod routes;
mod trash;
pub(crate) use {motion::*, previews::*, queue::*, routes::*, trash::*};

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

/// Uploads every original and thumbnail of this device that the folder lacks.
async fn upload(db: &Database, folder: &Folder, listing: &Listing) -> Result<()> {
    let rows: Vec<(String, String, String, Option<String>)> = db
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
    let missing: Vec<_> = rows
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
    let total = missing.len();
    for (done, (sha, path, root, thumb)) in missing.into_iter().enumerate() {
        db.originals
            .set_status(json!({"state": "uploading", "done": done, "total": total, "error": null}));
        // A file whose original stays out of the folder keeps its thumbnail out too.
        if !listing.media.contains_key(&sha)
            && !upload_original(db, folder, &sha, &path, &root).await?
        {
            continue;
        }
        if let Some(thumb) = thumb {
            upload_thumbnail(db, folder, listing, &sha, &thumb).await?;
        }
    }
    forget_listing(db);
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
    let local = db
        .library()
        .resolve_file(Path::new(root), Path::new(path))?;
    // A file deleted outside GoonCave since the last scan must not stop every other upload.
    if !tokio::fs::try_exists(&local).await? {
        eprintln!(
            "Skipped uploading {}: the file is no longer on this device. The next folder scan removes it.",
            &sha[..12]
        );
        return Ok(false);
    }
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

/// Gives files missing on this device the thumbnail another device stored in the folder, or a
/// better one than they have (see `replaces_thumbnail`).
async fn fetch_thumbnails(db: &Database, folder: &Folder, listing: &Listing) -> Result<()> {
    let wanted: Vec<(String, Option<String>)> = db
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
            if folder
                .download(&format!("{THUMBS}{name}"), part.path(), MAX_THUMBNAIL_BYTES)
                .await?
                .is_none()
            {
                continue;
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

/// any more leave the Gallery; their records wait until an original comes back.
/// Records which originals the folder holds, so sync shares a file's records only once another
/// device can open it. Rows of files missing here that neither the folder nor a booru can give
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

// ---- Worker ------------------------------------------------------------------------------

async fn pass(db: &Database) -> Result<()> {
    let folder = sync::connected_folder(db).await?;
    purge(db, folder.as_ref()).await?;
    let settings = db.call(|c| settings(c)).await?;
    let mut known = Arc::new(Listing::default());
    if let Some(folder) = &folder {
        let listing = listing(db, folder, true).await?;
        purge_folder(db, folder, &listing).await?;
        note_folder(db, &listing).await?;
        recall_set_aside(db, &listing).await?;
        if settings.upload {
            upload(db, folder, &listing).await?;
        }
        known = listing;
    }
    // A running scan may be finding the originals of remote rows right now, for example after the
    // library moved: downloading or freeing them meanwhile would fetch copies the disk already has.
    if db.scan.running.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    if !settings.keep_all {
        free_space(db, &known).await?;
    }
    download(db, settings.keep_all).await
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

#[cfg(test)]
mod tests;
