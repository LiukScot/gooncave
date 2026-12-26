//! Sync through a WebDAV folder or Google Drive. The folder holds a snapshot of every shared record with the
//! time of its last change, and small files with the changes made since; each device merges them into
//! its own database, newest change winning.
//!
//! Change times and deletion markers live in `sync_records`, not in the shared tables: a cycle
//! exports the shared records, compares them with the last known state and stamps what changed.
//! Every writer in the core therefore syncs without knowing about it. Records that belong to a
//! file use its SHA-256 as key, and sites use their preset key or address, so keys match across
//! devices.

use crate::{
    db::{read_setting, write_setting, Database, OWNER_ID},
    library::iso_millis,
    remote_folder::{Condition, Fetched, Folder, Put},
    Error, Result,
};
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde_json::{json, value::RawValue, Value};
use std::{
    collections::{HashMap, HashSet},
    io::{BufReader, Read, Write},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod activity;
pub(crate) use activity::CONSENT as ACTIVITY_CONSENT;
mod backups;
mod routes;
mod snapshot;
mod state;
pub(crate) use {backups::*, routes::*};
use {snapshot::*, state::*};

mod cycle;
mod device;
mod folder;
mod google_drive;
mod job;
mod pending;
pub(crate) use job::*;
use {cycle::*, device::*, folder::*, pending::*};

const SNAPSHOT: &str = "GoonCave/library.json.gz";
const FOLDER: &str = "GoonCave/";
const BACKUPS: &str = "GoonCave/backups/";
const KEEP_BACKUPS: usize = 14;
/// The start of an unfinished upload's name; its date follows.
const UPLOAD: &str = "upload-";
const FORMAT: u64 = 1;
/// A snapshot larger than this once unpacked is refused rather than filling memory.
const MAX_SNAPSHOT_BYTES: u64 = 1 << 30;
/// How long the database stays quiet after a change before the upload.
const QUIET: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(60);
/// Each upload adds a file every device reads, so automatic changes (a favorites sync, tagging)
/// upload at most this often. Leaving the app and Sync now still upload at once.
const CHANGE_GAP: Duration = Duration::from_secs(120);
/// Scrolling Subscriptions marks posts read every few seconds; when only read marks changed,
/// the upload waits this long instead, so browsing does not add a file every [`CHANGE_GAP`]. Leaving the app still uploads them at once.
const READ_MARK_GAP: Duration = Duration::from_secs(600);
/// How often the open app asks the folder for changes on a network that costs per byte. Elsewhere it asks every [`CHANGE_GAP`], since no
/// device uploads more often.
const METERED_GAP: Duration = Duration::from_secs(600);
const ATTEMPTS: usize = 3;
/// How long closing the app waits for the last upload.
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(15);

/// The folder this device syncs through; at most one of the two is stored.
const CONNECTION_KEY: &str = "sync.webdav";
const DRIVE_KEY: &str = "sync.googleDrive";
const BACKUP_KEY: &str = "sync.lastBackup";
/// Settings shared between devices. Grid columns, the cache size, WD14 and sync itself stay on
/// each device.
const SHARED_SETTINGS: &[&str] = &[
    activity::GROUP,
    "blacklist.settings",
    crate::duplicate_policy::SETTINGS_KEY,
    "shortcuts.bindings",
    "subscriptions.tags",
    "subscriptions.artists",
    "source_targets",
    "source_automatic",
    "source_display",
    "source_display_initialized",
    "trash.enabled",
    "explore.recentSearches",
];
/// The kinds each table feeds as a whole. Records of [`FILE_KINDS`] follow the hash of the
/// file a write touched instead: see [`track_files`].
fn kinds_of(table: &str) -> &'static [&'static str] {
    match table {
        // A favorite names its file by path.
        "files" | "favorite_items" => &["favorite"],
        "favorite_choices" => &["favorite_choice"],
        "read_marks" => &["read_post"],
        "user_settings" => &["setting", "pool"],
        "tag_aliases" => &["alias"],
        _ => &[],
    }
}
/// Kinds whose key starts with the hash of a file.
const FILE_KINDS: &[&str] = &[
    "wd14",
    "trash",
    "file",
    "tag",
    "suppression",
    "vote",
    "source",
    "relation",
    "read_file",
    "opened_file",
    "replaced",
];
/// Kinds whose key starts with a site that [`Sites::post_site`] finds under any name.
const POST_KINDS: &[&str] = &["read_post", "pool", "favorite_choice"];
/// Tables with rows of one file, and the hash of a row's file; `{row}` is `OLD` or `NEW`.
const FILE_TABLES: &[(&str, &str)] = &[
    ("files", "{row}.sha256"),
    ("file_tags", BY_FILE_ID),
    ("file_tag_suppressions", BY_FILE_ID),
    ("file_votes", BY_FILE_ID),
    ("provider_runs", BY_FILE_ID),
    ("file_post_relations", BY_FILE_ID),
    ("wd14_results", "{row}.sha256"),
    ("trash", "{row}.sha256"),
    ("file_replacements", "{row}.old_sha256"),
    // A file whose original reaches the folder, or that becomes a booru favorite, can share the
    // records it kept back.
    ("sync_folder_originals", "{row}.sha256"),
    (
        "favorite_items",
        "(SELECT sha256 FROM files WHERE path = {row}.file_path)",
    ),
    (
        "read_marks",
        "CASE WHEN {row}.scope IN ('file', 'opened') THEN (SELECT sha256 FROM files WHERE id = {row}.item_key) END",
    ),
];
// A row deleted with its file finds no hash; the file's own trigger names it.
const BY_FILE_ID: &str = "(SELECT sha256 FROM files WHERE id = {row}.file_id)";

/// Makes every write to a row of one file name that file's hash to `job`, so a stamp compares
/// only those files. The triggers are temporary: they live in `c` alone.
pub(crate) fn track_files(c: &Connection, job: Arc<Job>) -> Result<()> {
    c.create_scalar_function(
        "sync_file_written",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |ctx| {
            if let Some(sha) = ctx.get::<Option<String>>(0)? {
                job.file_written(sha);
            }
            Ok(rusqlite::types::Null)
        },
    )?;
    for (table, hash) in FILE_TABLES {
        for (event, rows) in [
            ("INSERT", &["NEW"][..]),
            ("UPDATE", &["OLD", "NEW"]),
            ("DELETE", &["OLD"]),
        ] {
            let calls: String = rows
                .iter()
                .map(|row| format!("SELECT sync_file_written({});", hash.replace("{row}", row)))
                .collect();
            c.execute_batch(&format!(
                "CREATE TEMP TRIGGER sync_{table}_{event} AFTER {event} ON main.{table} BEGIN {calls} END;"
            ))?;
        }
    }
    Ok(())
}
/// Kinds in the order they are applied: sites first, so records naming a site can find it.
const KINDS: &[&str] = &[
    "site",
    "setting",
    "pool",
    "alias",
    "wd14",
    "trash",
    "file",
    "tag",
    "suppression",
    "vote",
    "source",
    "relation",
    "read_file",
    "opened_file",
    "replaced",
    "read_post",
    "favorite_choice",
    "favorite",
];

pub(crate) fn now() -> String {
    iso_millis(SystemTime::now())
}

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

// ---- Keys --------------------------------------------------------------------------------

pub(crate) fn key(parts: &[&str]) -> String {
    serde_json::to_string(parts).expect("strings serialize")
}

fn parts(key: &str) -> Result<Vec<String>> {
    serde_json::from_str(key).map_err(|e| Error::Storage(format!("invalid sync key {key}: {e}")))
}

// ---- Export ------------------------------------------------------------------------------

/// Each record's data as JSON text, keyed by kind and record key. Text is far smaller than a
/// parsed [`Value`], and the default `serde_json` map sorts keys, so equal data always has equal text.
type Records = HashMap<(String, String), String>;

fn json_text(raw: &str, what: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|e| Error::Storage(format!("invalid {what}: {e}")))
}

mod export;
use export::export;
use export::export_kinds;

// ---- Apply -------------------------------------------------------------------------------

/// Keep unresolved source preferences. Dropping the last one would silently select Any site.
fn setting_sites(name: &str, value: &mut Value, token: impl Fn(&str) -> Option<String>) {
    if name == crate::duplicate_policy::SETTINGS_KEY {
        if let Some(sites) = value
            .get_mut("preferredProviders")
            .and_then(Value::as_array_mut)
        {
            *sites = sites
                .iter()
                .filter_map(|site| token(site.as_str()?))
                .map(Value::from)
                .collect();
        }
    } else if matches!(name, "source_targets" | "source_display") {
        if let Some(sites) = value.as_array_mut() {
            for site in sites {
                if let Some(local) = site.as_str().and_then(&token) {
                    *site = Value::String(local);
                }
            }
        }
    }
}

mod apply;
use apply::apply;

// ---- Cycle -------------------------------------------------------------------------------

mod connection;
use connection::*;

/// Whether a sync folder is connected.
pub(crate) fn connected(c: &Connection) -> Result<bool> {
    Ok(connection(c)?.is_some())
}

/// The connected sync folder, if any.
pub(crate) async fn connected_folder(db: &Database) -> Result<Option<Folder>> {
    match db.call(|c| connection(c)).await? {
        Some(saved) => open_folder(&db.sync, saved).map(Some),
        None => Ok(None),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Trigger {
    /// Start, a new connection or "Sync now": always read the folder.
    Full,
    /// A local change: read and write the folder only when something needs uploading.
    Change,
    /// The app closes: like [`Trigger::Change`], without the uploads of the whole library that
    /// can wait, since the system leaves it a few seconds.
    Leave,
    /// Time passed: ask the folder for changes of other devices, and do nothing when it has none.
    Check,
}

/// Runs one cycle if a folder is connected and records the outcome in the status. Waits for a
/// cycle already running. When the owner connects another folder or disconnects meanwhile, it
/// stops, lets that happen and starts over with what is connected then.
pub(crate) async fn run(db: &Database, trigger: Trigger) -> Result<()> {
    let mut stopped = false;
    loop {
        // Before the wait, so no request to stop can pass between it and the cycle.
        let mut stop = db.sync.stop.subscribe();
        let _running = db.sync.running.lock().await;
        tokio::select! {
            biased;
            _ = stop.changed() => {}
            result = run_once(db, if stopped { Trigger::Full } else { trigger }, stopped) => return result,
        }
        stopped = true;
        // The cycle may have stopped between reading the local changes and storing them.
        db.sync.mark_all_dirty();
    }
}

/// `resumed` says an earlier cycle stopped halfway through applying a folder's records.
async fn run_once(db: &Database, trigger: Trigger, resumed: bool) -> Result<()> {
    let Some(saved) = db.call(|c| connection(c)).await? else {
        // Imported records still wait for their files without a folder.
        db.sync.changed.store(false, Ordering::Relaxed);
        db.sync.set_status(json!({"state": "off", "error": null}));
        if resumed {
            mark_equal_applied(db).await?;
        }
        apply_pending_in_steps(db).await?;
        return Ok(());
    };
    db.sync
        .set_status(json!({"state": "syncing", "error": null}));
    let result = async {
        let place = saved.place();
        let folder = open_folder(&db.sync, saved)?;
        cycle(db, &folder, &place, trigger).await
    }
    .await;
    match &result {
        Ok(did) => {
            db.sync
                .set_status(json!({"state": "idle", "lastSyncAt": now(), "error": null}));
            if *did {
                db.originals.wake.notify_one();
                db.originals.previews_wake.notify_one();
            }
        }
        Err(error) => {
            eprintln!("Sync failed: {error}");
            db.sync
                .set_status(json!({"state": "error", "error": error.to_string()}));
        }
    }
    result.map(|_| ())
}

/// Reads the folder on start and while the app runs, and uploads a few seconds after a change, at
/// most once per [`CHANGE_GAP`]. iOS suspends it with the app, so the first look on return finds
/// the read due. Runs until dropped.
pub(crate) async fn watch(db: Database) {
    let mut trigger = Some(Trigger::Full);
    let mut retry_at: Option<Instant> = None;
    let mut last_run: Option<Instant> = None;
    loop {
        // After a failure, local changes wait for the retry instead of failing again at once.
        if trigger.is_none()
            && retry_at.is_none()
            && last_run.is_none_or(|at| at.elapsed() >= db.sync.gap())
            && db.sync.due()
        {
            trigger = Some(Trigger::Change);
        }
        if trigger.is_none() && retry_at.is_some_and(|at| Instant::now() >= at) {
            trigger = Some(Trigger::Full);
        }
        if trigger.is_none()
            && retry_at.is_none()
            && db.sync.read_due(crate::best_quality::on_unmetered())
        {
            trigger = Some(Trigger::Check);
        }
        if let Some(current) = trigger.take() {
            if current != Trigger::Change {
                db.sync.last_read.store(millis(), Ordering::Relaxed);
            }
            // A check uploads nothing by itself, so it does not hold up the next upload.
            if current != Trigger::Check {
                last_run = Some(Instant::now());
            }
            retry_at = run(&db, current)
                .await
                .err()
                .map(|_| Instant::now() + RETRY);
            release_freed_memory();
        }
        tokio::select! {
            _ = db.sync.wake.notified() => trigger = Some(Trigger::Full),
            _ = tokio::time::sleep(POLL) => {}
        }
    }
}

/// Caps glibc at two malloc arenas. Call it before starting threads. By default glibc gives
/// up to eight arenas per core, and a sync cycle's millions of short allocations spread over
/// the blocking threads left a large library at 3.6 GB resident with under 1 GB in use.
pub fn limit_memory_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only changes the allocator's tuning.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// A cycle holds every record in memory at once. glibc keeps what it frees in each
/// thread's arena, so without this a large library stays at gigabytes of resident memory.
pub(crate) fn release_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only returns free heap pages to the system.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The upload when the app closes.
pub(crate) async fn flush(db: &Database) {
    if let Err(error) = run(db, Trigger::Leave).await {
        eprintln!("Cannot upload the last changes before closing: {error}");
    }
}

#[cfg(test)]
pub(crate) mod tests;
