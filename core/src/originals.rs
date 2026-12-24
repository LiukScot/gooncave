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
    media,
    remote_folder::Folder,
    sync,
    transfers::{self, Outcome, Transfers},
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

mod fetch;
mod upload;
pub(crate) use fetch::*;
use upload::*;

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

/// Whether this device uploads its originals to the sync folder.
pub(crate) fn uploads(c: &Connection) -> Result<bool> {
    Ok(settings(c)?.upload)
}

/// SQL that is true for a row of `files f` this device keeps whatever the setting.
const KEPT: &str = "f.sha256 IN (SELECT sha256 FROM kept_files)";
/// How old the last full reading of a site's favorites may be to vouch for them. The full sync
/// runs once a day, so one missed day does not stop freeing space.
const LISTING_VOUCHES_HOURS: u32 = 48;
/// A favorite of the file in `f` that the last full favorites sync did not find missing.
pub(crate) const OFFERED: &str = "SELECT 1 FROM favorite_items fav
    WHERE fav.user_id = lf.user_id AND fav.file_path = f.path
      AND NOT EXISTS (SELECT 1 FROM missing_favorites m
        WHERE m.provider = fav.provider AND m.remote_id = fav.remote_id)";

/// Whether a booru can give the file in `f`, of the folder `lf`, back once it leaves this device.
/// The site must have listed the post lately, unless this device `just_downloaded` the file.
fn on_booru(just_downloaded: bool) -> String {
    if just_downloaded {
        return format!("EXISTS ({OFFERED})");
    }
    format!(
        "EXISTS ({OFFERED} AND EXISTS (SELECT 1 FROM favorite_listings l
           WHERE l.provider = fav.provider AND l.completed_at >
             strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-{LISTING_VOUCHES_HOURS} hours')))"
    )
}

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
    /// background until a restart or until this device uses another sync folder.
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
    /// Stops the worker's pass once this device uses another sync folder, or none.
    folder_changed: tokio::sync::Notify,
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

    fn forget_listing(&self) {
        *self.listing.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Lets go of the last sync folder, once this device uses another one or none. What the last
    /// folder could not give or take says nothing about the next one, so those files start over.
    pub(crate) fn leave_folder(&self) {
        self.forget_listing();
        self.failed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.postponed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        // The system keeps trying a server that is gone for days, which would fill the queue.
        // Each entry leaves `enqueued` once the system reports the cancellation.
        if let Some(transfers) = transfers::get() {
            self.enqueued
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .filter(|key| key.starts_with(queue::FOLDER_KEY))
                .for_each(|key| transfers.cancel(key));
        }
        self.folder_changed.notify_one();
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
    db.originals.forget_listing();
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
        let result = tokio::select! {
            result = pass(&db) => result,
            // The rest of the pass would still go to the folder it started with.
            () = db.originals.folder_changed.notified() => continue,
        };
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
