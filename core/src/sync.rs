//! Sync through a WebDAV folder. The folder holds one snapshot of every shared record with the
//! time of its last change; each device merges it into its own database, newest change winning.
//!
//! Change times and deletion markers live in `sync_records`, not in the shared tables: a cycle
//! exports the shared records, compares them with the last known state and stamps what changed.
//! Every writer in the core therefore syncs without knowing about it. Records that belong to a
//! file use its SHA-256 as key, and sites use their preset key or address, so keys match across
//! devices.

use crate::{
    db::{read_setting, write_setting, Database, OWNER_ID},
    library::iso_millis,
    webdav::{Condition, Fetched, Folder, Put},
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

mod backups;
mod routes;
mod snapshot;
mod state;
pub(crate) use {backups::*, routes::*};
use {snapshot::*, state::*};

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
/// Each cycle reads and writes the whole snapshot, tens of megabytes for a large library, so
/// automatic changes (a favorites sync, tagging) upload at most this often. Leaving the app and
/// Sync now still upload at once.
const CHANGE_GAP: Duration = Duration::from_secs(120);
const ATTEMPTS: usize = 3;
/// How long closing the app waits for the last upload.
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(15);

const CONNECTION_KEY: &str = "sync.webdav";
const BACKUP_KEY: &str = "sync.lastBackup";
/// Settings shared between devices. Grid columns, the cache size, WD14 and sync itself stay on
/// each device.
const SHARED_SETTINGS: &[&str] = &[
    "blacklist.settings",
    crate::duplicate_policy::SETTINGS_KEY,
    "shortcuts.bindings",
    "subscriptions.tags",
    "subscriptions.artists",
    "source_targets",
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

/// What changed since the last stamp.
#[derive(Debug, PartialEq)]
struct Dirty {
    /// Kinds compared whole.
    kinds: HashSet<&'static str>,
    /// Files whose records of [`FILE_KINDS`] are compared; `None` compares every file.
    files: Option<HashSet<String>>,
}

impl Dirty {
    fn all() -> Self {
        Self {
            kinds: KINDS.iter().copied().collect(),
            files: None,
        }
    }

    fn none() -> Self {
        Self {
            kinds: HashSet::new(),
            files: Some(HashSet::new()),
        }
    }

    fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.files.as_ref().is_some_and(HashSet::is_empty)
    }
}

pub(crate) struct Job {
    changed: AtomicBool,
    last_change: AtomicU64,
    /// Set while a cycle applies remote records, so its own writes do not count as changes.
    applying: AtomicBool,
    /// Local changes were stamped but not uploaded yet.
    pending_upload: AtomicBool,
    /// It starts full so the first stamp compares all.
    dirty: Mutex<Dirty>,
    /// A folder (address and user) and the ETag of its snapshot when that held exactly this
    /// device's records, so an unchanged snapshot is not downloaded and merged again.
    in_step: Mutex<Option<(String, String)>>,
    pub(crate) wake: tokio::sync::Notify,
    /// Held by a cycle, by connecting or disconnecting a folder and by the manual imports, so a
    /// cycle never overwrites imported records between its read of the folder and its save.
    pub(crate) running: tokio::sync::Mutex<()>,
    status: Mutex<Value>,
    /// What the waiting records depended on after the last pass that left some waiting.
    waited_on: Mutex<Option<String>>,
    /// Thumbnails of rows that applied records forgot, deleted from disk after the next stepped
    /// pass: the database thread cannot wait on file deletions.
    freed_thumbnails: Mutex<Vec<String>>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            changed: AtomicBool::new(false),
            last_change: AtomicU64::new(0),
            applying: AtomicBool::new(false),
            pending_upload: AtomicBool::new(false),
            dirty: Mutex::new(Dirty::all()),
            in_step: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
            running: tokio::sync::Mutex::new(()),
            status: Mutex::new(json!({"state": "off", "lastSyncAt": null, "error": null})),
            waited_on: Mutex::new(None),
            freed_thumbnails: Mutex::default(),
        }
    }
}

impl Job {
    /// Called by the database's update hook for every written row.
    pub(crate) fn written(&self, table: &str) {
        // Rows of a newly active folder enter the export without a write to `files`, and a site
        // names records of every kind.
        let every = matches!(table, "active_library_folders" | "user_booru_sites");
        let kinds = kinds_of(table);
        if !every && kinds.is_empty() && !FILE_TABLES.iter().any(|(name, _)| *name == table) {
            return;
        }
        // Applied records are compared again too, as a full export would.
        {
            let mut dirty = self.dirty.lock().unwrap_or_else(|p| p.into_inner());
            if every {
                *dirty = Dirty::all();
            } else {
                dirty.kinds.extend(kinds);
            }
        }
        if !self.applying.load(Ordering::Relaxed) {
            self.last_change.store(millis(), Ordering::Relaxed);
            self.changed.store(true, Ordering::Relaxed);
        }
    }

    /// Called by the triggers of [`track_files`] with the hash of each written file.
    fn file_written(&self, sha: String) {
        if let Some(files) = &mut self.dirty.lock().unwrap_or_else(|p| p.into_inner()).files {
            files.insert(sha);
        }
    }

    /// What to compare, emptying it. Call it on the main connection: while that is held no
    /// write is half done, so the stamp that follows reads every write counted here.
    fn take_dirty(&self) -> Dirty {
        std::mem::replace(
            &mut *self.dirty.lock().unwrap_or_else(|p| p.into_inner()),
            Dirty::none(),
        )
    }

    fn known_etag(&self, place: &str) -> Option<String> {
        self.in_step
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .filter(|(at, _)| at == place)
            .map(|(_, etag)| etag.clone())
    }

    fn set_in_step(&self, place: &str, etag: Option<String>) {
        *self.in_step.lock().unwrap_or_else(|p| p.into_inner()) =
            etag.map(|etag| (place.to_owned(), etag));
    }

    fn mark_all_dirty(&self) {
        *self.dirty.lock().unwrap_or_else(|p| p.into_inner()) = Dirty::all();
    }

    fn due(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
            && millis().saturating_sub(self.last_change.load(Ordering::Relaxed))
                >= QUIET.as_millis() as u64
    }

    fn set_status(&self, patch: Value) {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        for (key, value) in patch.as_object().into_iter().flatten() {
            status[key] = value.clone();
        }
    }

    pub(crate) fn snapshot(&self) -> Value {
        self.status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

// ---- Keys --------------------------------------------------------------------------------

pub(crate) fn key(parts: &[&str]) -> String {
    serde_json::to_string(parts).expect("strings serialize")
}

fn parts(key: &str) -> Result<Vec<String>> {
    serde_json::from_str(key).map_err(|e| Error::Storage(format!("invalid sync key {key}: {e}")))
}

struct SiteRow {
    id: String,
    preset: Option<String>,
    base: String,
}

/// Translates between this device's site ids and keys every device shares.
struct Sites(Vec<SiteRow>);

impl Sites {
    fn load(c: &Connection) -> Result<Self> {
        let mut statement =
            c.prepare("SELECT id, preset_key, base_url FROM user_booru_sites WHERE user_id = ?1")?;
        let rows = statement
            .query_map([OWNER_ID], |r| {
                Ok(SiteRow {
                    id: r.get(0)?,
                    preset: r.get(1)?,
                    base: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Self(rows))
    }

    fn shared(site: &SiteRow) -> String {
        site.preset
            .clone()
            .unwrap_or_else(|| format!("url:{}", site.base))
    }

    /// A tag source, relation source or favorite provider may name a site by its random id;
    /// everything else (preset keys, `MANUAL`, `WD14`) is already shared.
    fn share_token(&self, token: &str) -> String {
        match self.0.iter().find(|s| s.id == token) {
            Some(site) => Self::shared(site),
            None => token.to_owned(),
        }
    }

    fn local_token(&self, token: &str) -> Option<String> {
        match token.strip_prefix("url:") {
            Some(base) => self.0.iter().find(|s| s.base == base).map(|s| s.id.clone()),
            None => Some(token.to_owned()),
        }
    }

    fn share_id(&self, id: &str) -> Option<String> {
        self.0.iter().find(|s| s.id == id).map(Self::shared)
    }

    fn local_id(&self, shared: &str) -> Option<String> {
        self.0
            .iter()
            .find(|s| Self::shared(s) == shared)
            .map(|s| s.id.clone())
    }

    /// Like [`Self::local_id`], but a device that added a site by hand names it by its
    /// address, also where this device has it as a preset.
    fn post_site(&self, shared: &str) -> Option<String> {
        self.local_id(shared).or_else(|| {
            let base = shared.strip_prefix("url:")?;
            self.0.iter().find(|s| s.base == base).map(|s| s.id.clone())
        })
    }

    /// The key this device exports for a post record that another device names by the address
    /// of a site this device shares under another name.
    fn own_post_key(&self, parts: &[String]) -> Option<String> {
        let own = self.share_id(&self.post_site(parts.first()?)?)?;
        (own != parts[0]).then(|| {
            let mut parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            parts[0] = &own;
            key(&parts)
        })
    }
}

/// What this device has: its files by hash and its sites.
pub(crate) struct Device {
    files: HashMap<String, Vec<(String, String)>>,
    sites: Sites,
    /// Files whose original another device can get: the sync folder held it at the last
    /// listing, or a booru favorite has it.
    reachable: HashSet<String>,
    /// Files the folder already has a file record of, from this device or another.
    known: HashSet<String>,
}

impl Device {
    pub(crate) fn load(c: &Connection) -> Result<Self> {
        let mut files: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut statement = c.prepare(
            "SELECT f.sha256, f.id, f.path FROM files f JOIN library_folders lf ON lf.id = f.folder_id
             ORDER BY f.created_at, f.id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            files
                .entry(row.get(0)?)
                .or_default()
                .push((row.get(1)?, row.get(2)?));
        }
        Ok(Self {
            files,
            sites: Sites::load(c)?,
            reachable: HashSet::new(),
            known: HashSet::new(),
        })
    }

    /// [`Device::load`] plus what decides which files the folder may hear of.
    fn load_sharing(c: &Connection) -> Result<Self> {
        fn hashes(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<HashSet<String>> {
            let mut statement = c.prepare(sql)?;
            let found = statement
                .query_map(p, |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(found)
        }
        Ok(Self {
            reachable: hashes(
                c,
                "SELECT sha256 FROM sync_folder_originals
                 UNION SELECT f.sha256 FROM favorite_items fav JOIN files f ON f.path = fav.file_path
                   WHERE fav.user_id = ?1
                 UNION SELECT json_extract(data, '$.sha256') FROM sync_records
                   WHERE kind = 'favorite' AND json_extract(data, '$.sha256') IS NOT NULL",
                [OWNER_ID],
            )?,
            known: hashes(
                c,
                "SELECT json_extract(record_key, '$[0]') FROM sync_records WHERE kind = 'file'",
                [],
            )?,
            ..Self::load(c)?
        })
    }

    /// Whether this file's records may leave the device. A file whose original no other device
    /// can get, and that the folder has never heard of, stays private: its records are neither
    /// shared nor counted as deleted, until its original reaches the folder.
    fn shares(&self, sha: &str) -> bool {
        self.reachable.contains(sha) || self.known.contains(sha)
    }

    /// Whether a record missing from this device's export was deleted here, rather than
    /// belonging to a file or site this device does not have.
    fn holds(&self, kind: &str, key: &[String]) -> bool {
        let has_file = |i: usize| key.get(i).is_some_and(|sha| self.files.contains_key(sha));
        let has_token = |i: usize| {
            key.get(i)
                .is_some_and(|t| self.sites.local_token(t).is_some())
        };
        match kind {
            "file" | "suppression" | "vote" | "source" | "read_file" | "opened_file" => has_file(0),
            "tag" => has_file(0) && has_token(2),
            "relation" => has_file(0) && has_token(1),
            _ if POST_KINDS.contains(&kind) => key
                .first()
                .is_some_and(|s| self.sites.post_site(s).is_some()),
            "favorite" => has_token(0),
            _ => true,
        }
    }
}

// ---- Export ------------------------------------------------------------------------------

/// Each record's data as JSON text, keyed by kind and record key. Text is far smaller than a
/// parsed [`Value`], and the default `serde_json` map sorts keys, so equal data always has equal text.
pub(crate) type Records = HashMap<(String, String), String>;

fn json_text(raw: &str, what: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|e| Error::Storage(format!("invalid {what}: {e}")))
}

mod export;
pub(crate) use export::export;
use export::export_kinds;

// ---- Apply -------------------------------------------------------------------------------

/// Rewrites the sites a duplicate policy setting prefers with `token`, dropping the ones it cannot
/// name. Custom sites have a random id on each device; the folder names them by address.
fn preferred_sites(value: &mut Value, token: impl Fn(&str) -> Option<String>) {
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
}

mod apply;
use apply::apply;

/// Waiting records read at once; bounds memory however many records wait.
const APPLY_BATCH: i64 = 5_000;

/// What decides whether a waiting record can apply: the waiting records themselves, the files,
/// the sites and the originals the folder holds. Equal values mean another pass would apply nothing.
fn waiting_on(c: &Connection) -> Result<String> {
    Ok(c.query_row(
        "SELECT (SELECT count(*) || ':' || coalesce(max(changed_at), '') FROM sync_records WHERE applied = 0)
            || '|' || (SELECT count(*) || ':' || coalesce(max(rowid), 0) || ':' || coalesce(max(updated_at), '') FROM files)
            || '|' || (SELECT count(*) || ':' || coalesce(max(updated_at), '') FROM user_booru_sites)
            || '|' || (SELECT count(*) || ':' || coalesce(max(rowid), 0) FROM sync_folder_originals)",
        [],
        |r| r.get(0),
    )?)
}

/// Where a pass over the waiting records stands between two holds of the database.
#[derive(Default)]
struct ApplyPass {
    started: bool,
    kind: usize,
    after: String,
    applied: usize,
    /// `Job::last_change` when the pass started.
    changes_at_start: u64,
}

/// How long one step of a pass holds the database. A pass over a large folder takes minutes,
/// and every screen of the app waits while a step runs.
const APPLY_STEP: Duration = Duration::from_millis(200);

/// Applies every waiting record this device can apply now, holding the database throughout.
fn apply_pending(c: &mut Connection, job: &Job) -> Result<usize> {
    let mut pass = ApplyPass::default();
    while !apply_step(c, job, &mut pass, None)? {}
    Ok(pass.applied)
}

/// Like [`apply_pending`], in short steps that let the rest of the app use the database.
async fn apply_pending_in_steps(db: &Database) -> Result<usize> {
    // Files apply before their favorites, so between steps a synced file has no favorite yet:
    // a favorites sync would download the post again, and opening the file would find no site.
    let _favorites = db.favorites.writes.lock().await;
    let mut pass = ApplyPass::default();
    loop {
        let worker = db.clone();
        let (done, next) = db
            .call(move |c| {
                let mut pass = pass;
                let done = apply_step(c, &worker.sync, &mut pass, Some(APPLY_STEP))?;
                Ok((done, pass))
            })
            .await?;
        pass = next;
        if done {
            remove_freed_thumbnails(db).await?;
            return Ok(pass.applied);
        }
    }
}

/// Deletes the thumbnails the records applied so far freed, unless a row uses them again.
async fn remove_freed_thumbnails(db: &Database) -> Result<()> {
    let freed = std::mem::take(
        &mut *db
            .sync
            .freed_thumbnails
            .lock()
            .unwrap_or_else(|p| p.into_inner()),
    );
    // Thumbnails are named from the content hash: a row added since the step that freed one
    // may use it again.
    let unused = db
        .call(move |c| {
            let mut unused = Vec::new();
            for thumb in freed {
                if !crate::library::thumb_in_use(c, &thumb)? {
                    unused.push(thumb);
                }
            }
            Ok(unused)
        })
        .await?;
    crate::library::remove_thumbnails(&db.library().thumbnails, unused).await;
    Ok(())
}

/// Applies waiting records from where `pass` stands until the pass ends (`true`) or `budget`
/// runs out (`false`). A step commits what it applied, and the next one goes on from there.
fn apply_step(
    c: &mut Connection,
    job: &Job,
    pass: &mut ApplyPass,
    budget: Option<Duration>,
) -> Result<bool> {
    if !pass.started {
        if !pass_needed(c, job)? {
            return Ok(true);
        }
        pass.started = true;
        pass.changes_at_start = job.last_change.load(Ordering::Relaxed);
    }
    let deadline = budget.map(|budget| Instant::now() + budget);
    // Only while a step runs: between steps, what the person changes is a change to upload.
    job.applying.store(true, Ordering::Relaxed);
    let mut freed = Vec::new();
    let result = apply_kinds(c, pass, deadline, &mut freed);
    job.applying.store(false, Ordering::Relaxed);
    let done = result?;
    // `Ok` comes only after the step committed, so these rows are gone for good.
    job.freed_thumbnails
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .append(&mut freed);
    if done {
        // A file added between steps may unblock records in a range this pass already read, so
        // the next pass runs even when the waiting records look the same.
        let unchanged = job.last_change.load(Ordering::Relaxed) == pass.changes_at_start;
        *job.waited_on.lock().unwrap_or_else(|p| p.into_inner()) = if unchanged {
            Some(waiting_on(c)?)
        } else {
            None
        };
    }
    Ok(done)
}

/// Whether a pass could apply anything: some record waits, and something it may wait on changed
/// since the last pass that ended with nothing more to apply.
fn pass_needed(c: &Connection, job: &Job) -> Result<bool> {
    let waiting: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_records WHERE applied = 0)",
        [],
        |r| r.get(0),
    )?;
    if !waiting {
        return Ok(false);
    }
    let before = waiting_on(c)?;
    let waited_on = job.waited_on.lock().unwrap_or_else(|p| p.into_inner());
    Ok(waited_on.as_deref() != Some(before.as_str()))
}

/// Applies the waiting records of each kind in [`KINDS`] order from where `pass` stands, in one
/// transaction. Returns `false` when `deadline` passed first; what was applied is committed.
fn apply_kinds(
    c: &mut Connection,
    pass: &mut ApplyPass,
    deadline: Option<Instant>,
    freed: &mut Vec<String>,
) -> Result<bool> {
    let mut device = Device::load_sharing(c)?;
    let mut tx = c.transaction()?;
    while let Some(kind) = KINDS.get(pass.kind) {
        // Records applied earlier in this pass may be what a later kind needs.
        if *kind == "tag" {
            device = Device {
                reachable: std::mem::take(&mut device.reachable),
                known: std::mem::take(&mut device.known),
                ..Device::load(&tx)?
            };
        }
        if !apply_kind(&mut tx, &device, kind, pass, deadline, freed)? {
            tx.commit()?;
            return Ok(false);
        }
        if *kind == "site" {
            device.sites = Sites::load(&tx)?;
        }
        pass.kind += 1;
        pass.after.clear();
    }
    if pass.applied > 0 {
        crate::boorus::adopt_foreign_site_keys(&tx)?;
    }
    tx.commit()?;
    Ok(true)
}

/// Applies the waiting records of `kind` after `pass.after`, in key order. Returns `false` when
/// `deadline` passed first; nothing is committed here.
fn apply_kind(
    tx: &mut Transaction,
    device: &Device,
    kind: &str,
    pass: &mut ApplyPass,
    deadline: Option<Instant>,
    freed: &mut Vec<String>,
) -> Result<bool> {
    loop {
        let batch = waiting_batch(tx, kind, &pass.after)?;
        if batch.is_empty() {
            return Ok(true);
        }
        for (key, data) in batch {
            if apply_record(tx, device, kind, &key, data, freed)? {
                pass.applied += 1;
            }
            pass.after = key;
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(false);
            }
        }
    }
}

/// The next [`APPLY_BATCH`] waiting records of `kind` after the key `after`, in key order.
fn waiting_batch(
    tx: &Connection,
    kind: &str,
    after: &str,
) -> Result<Vec<(String, Option<String>)>> {
    let mut statement = tx.prepare_cached(
        "SELECT record_key, data FROM sync_records
         WHERE kind = ?1 AND applied = 0 AND record_key > ?2 ORDER BY record_key LIMIT ?3",
    )?;
    let rows = statement.query_map(params![kind, after, APPLY_BATCH], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Applies one waiting record and marks it applied. Returns `false` when it keeps waiting: this
/// device lacks what it needs, or it is damaged, which is logged instead of stopping every
/// other record. The thumbnails it frees are added to `freed`.
fn apply_record(
    tx: &mut Transaction,
    device: &Device,
    kind: &str,
    key: &str,
    data: Option<String>,
    freed: &mut Vec<String>,
) -> Result<bool> {
    let data = data.map(|raw| json_text(&raw, "sync record")).transpose()?;
    // A dropped savepoint rolls back, so a record that fails leaves nothing half written.
    let point = tx.savepoint()?;
    let mut thumbnails = Vec::new();
    match apply(
        &point,
        device,
        kind,
        &parts(key)?,
        data.as_ref(),
        &mut thumbnails,
    ) {
        Ok(true) => {
            point.execute(
                "UPDATE sync_records SET applied = 1 WHERE kind = ?1 AND record_key = ?2",
                params![kind, key],
            )?;
            point.commit()?;
            freed.append(&mut thumbnails);
            Ok(true)
        }
        Ok(false) => Ok(false),
        Err(error) => {
            eprintln!("Cannot apply the {kind} sync record {key}: {error}");
            Ok(false)
        }
    }
}

// ---- Cycle -------------------------------------------------------------------------------

struct Saved {
    url: String,
    username: String,
    password: String,
}

fn connection(c: &Connection) -> Result<Option<Saved>> {
    let saved = read_setting(c, CONNECTION_KEY, &Value::Null)?;
    if saved.is_null() {
        return Ok(None);
    }
    let invalid = || Error::Storage("invalid sync connection setting".into());
    Ok(Some(Saved {
        url: saved["url"].as_str().ok_or_else(invalid)?.to_owned(),
        username: saved["username"].as_str().ok_or_else(invalid)?.to_owned(),
        password: saved["password"].as_str().ok_or_else(invalid)?.to_owned(),
    }))
}

/// The connected sync folder, if any.
pub(crate) async fn connected_folder(db: &Database) -> Result<Option<Folder>> {
    match db.call(|c| connection(c)).await? {
        Some(saved) => Ok(Some(Folder::new(
            &saved.url,
            &saved.username,
            &saved.password,
        )?)),
        None => Ok(None),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Trigger {
    /// Start, a new connection or "Sync now": always read the folder.
    Full,
    /// A local change: read and write the folder only when something needs uploading.
    Change,
}

/// Stamps the kinds whose tables were written since the last stamp.
async fn stamp_dirty(db: &Database, at: String) -> Result<bool> {
    let job = db.sync.clone();
    let dirty = db.call(move |_| Ok(job.take_dirty())).await?;
    let result = async {
        let changes = db.sync_read(move |c| compare(c, &dirty)).await?;
        db.call(move |c| write(c, &at, changes)).await
    }
    .await;
    if result.is_err() {
        db.sync.mark_all_dirty();
    }
    result
}

async fn cycle(db: &Database, folder: &Folder, place: &str, trigger: Trigger) -> Result<()> {
    let job = &db.sync;
    job.changed.store(false, Ordering::Relaxed);
    let fresh = never_applied(db).await?;
    if fresh {
        // Nothing stored to compare with: every kind has to be stamped, and the folder read.
        job.mark_all_dirty();
        job.set_in_step(place, None);
    } else if stamp_dirty(db, now()).await? {
        // A device joining a folder takes the folder's version of shared records first; stamping
        // first would make every local record newer than the folder's.
        job.pending_upload.store(true, Ordering::Relaxed);
    }
    apply_pending_in_steps(db).await?;
    if trigger == Trigger::Change && !job.pending_upload.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut first = fresh;
    for _ in 0..ATTEMPTS {
        let known = job.known_etag(place);
        let (mut behind, absent, etag) = match folder.get(SNAPSHOT, known.as_deref()).await? {
            // The folder still holds exactly the records this device had then; only the
            // changes stamped since are new.
            Fetched::Unchanged => (job.pending_upload.load(Ordering::Relaxed), false, known),
            fetched => merge_snapshot(db, folder, fetched).await?,
        };
        apply_pending_in_steps(db).await?;
        if first {
            first = false;
            behind |= stamp_dirty(db, now()).await?;
        }
        behind |= absent;
        if !behind {
            job.pending_upload.store(false, Ordering::Relaxed);
            job.set_in_step(place, etag);
            return backup(db, folder, None).await;
        }
        let body = db.sync_read(snapshot).await?;
        let condition = match &etag {
            _ if absent => Condition::Absent,
            Some(etag) => Condition::Matches(etag),
            // A server without ETags cannot detect a concurrent write; the next merge repairs it.
            None => Condition::Any,
        };
        match folder
            .put(SNAPSHOT, temporary(), body.clone(), condition)
            .await?
        {
            Put::Written(etag) => {
                job.pending_upload.store(false, Ordering::Relaxed);
                job.set_in_step(place, etag);
                return backup(db, folder, Some(body)).await;
            }
            Put::Stale => job.set_in_step(place, None),
        }
    }
    Err(Error::Remote(
        "Another device kept changing the sync folder. GoonCave will try again shortly.".into(),
    ))
}

/// Whether this device has never applied a record, as on its first cycle with a folder.
async fn never_applied(db: &Database) -> Result<bool> {
    db.call(|c| {
        Ok(c.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sync_records WHERE applied = 1)",
            [],
            |r| r.get(0),
        )?)
    })
    .await
}

/// Stores the records of the folder's snapshot that are newer than this device's. Returns
/// whether the folder lacks records of this device, whether it has no snapshot, and its ETag.
async fn merge_snapshot(
    db: &Database,
    folder: &Folder,
    fetched: Fetched,
) -> Result<(bool, bool, Option<String>)> {
    let absent = matches!(fetched, Fetched::Missing);
    let (bytes, etag) = match fetched {
        Fetched::Found(bytes, etag) => (Some(bytes), etag),
        _ => (None, None),
    };
    let received = bytes.as_ref().map_or(0, Vec::len);
    let read = db
        .sync_read(move |c| newer_than_stored(c, bytes.as_deref()))
        .await?;
    let (newer, behind) = match read {
        Ok(read) => read,
        // What cannot be read is lost either way: take the latest readable backup,
        // then replace the damaged file with everything this device holds.
        Err(Unreadable::Damaged) => {
            eprintln!("The sync file is damaged; rebuilding it from the latest backup.");
            eprintln!(
                "[developer] The damaged sync file had {received} bytes and ETag {}",
                etag.as_deref().unwrap_or("none")
            );
            (latest_backup(db, folder).await?, true)
        }
        Err(Unreadable::Newer) => return Err(newer_format()),
    };
    db.call(move |c| save_newer(c, newer)).await?;
    Ok((behind, absent, etag))
}

fn newer_format() -> Error {
    Error::Remote(
        "Another device synced with a newer GoonCave. Update GoonCave on this device to keep syncing."
            .into(),
    )
}

/// The records of the newest backup this device can read; none when no backup is readable.
async fn latest_backup(db: &Database, folder: &Folder) -> Result<Vec<Remote>> {
    let mut names = folder.list(BACKUPS).await?;
    names.retain(|name| name.ends_with(".json.gz"));
    names.sort();
    for name in names.iter().rev() {
        let Fetched::Found(bytes, _) = folder.get(&format!("{BACKUPS}{name}"), None).await? else {
            continue;
        };
        match db
            .sync_read(move |c| newer_than_stored(c, Some(&bytes)))
            .await?
        {
            Ok((newer, _)) => return Ok(newer),
            Err(Unreadable::Damaged) => {
                eprintln!("Sync backup {name} is damaged too; trying an older one.")
            }
            Err(Unreadable::Newer) => return Err(newer_format()),
        }
    }
    Ok(Vec::new())
}

/// Writes today's backup once a day and keeps the latest [`KEEP_BACKUPS`].
async fn backup(db: &Database, folder: &Folder, body: Option<Vec<u8>>) -> Result<()> {
    let today = now()[..10].to_owned();
    let last = db
        .call(|c| read_setting(c, BACKUP_KEY, &Value::Null))
        .await?;
    if last.as_str() == Some(today.as_str()) {
        return Ok(());
    }
    let body = match body {
        Some(body) => body,
        None => db.sync_read(snapshot).await?,
    };
    folder.create_folder(BACKUPS).await?;
    folder
        .put(
            &format!("{BACKUPS}{today}.json.gz"),
            temporary(),
            body,
            Condition::Any,
        )
        .await?;
    prune(folder).await?;
    db.call(move |c| write_setting(c, BACKUP_KEY, &json!(today)))
        .await
}

/// A new path for an upload. [`prune`] reads the date to find what a cut upload left.
fn temporary() -> String {
    format!(
        "{FOLDER}{UPLOAD}{}-{}.tmp",
        &now()[..10],
        uuid::Uuid::new_v4()
    )
}

/// Keeps the latest [`KEEP_BACKUPS`] and deletes unfinished uploads more than a day old; a
/// newer one may still be another device's upload.
async fn prune(folder: &Folder) -> Result<()> {
    let yesterday = iso_millis(SystemTime::now() - Duration::from_secs(24 * 60 * 60));
    for name in folder.list(FOLDER).await? {
        let date = name
            .strip_prefix(UPLOAD)
            .filter(|rest| rest.ends_with(".tmp"))
            .and_then(|rest| rest.get(..10));
        if date.is_some_and(|date| date < &yesterday[..10]) {
            folder.discard(&format!("{FOLDER}{name}")).await?;
        }
    }
    let mut names: Vec<String> = folder
        .list(BACKUPS)
        .await?
        .into_iter()
        .filter(|name| name.ends_with(".json.gz"))
        .collect();
    names.sort();
    let excess = names.len().saturating_sub(KEEP_BACKUPS);
    for name in &names[..excess] {
        folder.delete(&format!("{BACKUPS}{name}")).await?;
    }
    Ok(())
}

/// Runs one cycle if a folder is connected and records the outcome in the status. Waits for a
/// cycle already running.
pub(crate) async fn run(db: &Database, trigger: Trigger) -> Result<()> {
    let _running = db.sync.running.lock().await;
    let Some(saved) = db.call(|c| connection(c)).await? else {
        // Imported records still wait for their files without a folder.
        db.sync.changed.store(false, Ordering::Relaxed);
        apply_pending_in_steps(db).await?;
        db.sync.set_status(json!({"state": "off", "error": null}));
        return Ok(());
    };
    db.sync
        .set_status(json!({"state": "syncing", "error": null}));
    let result = async {
        let folder = Folder::new(&saved.url, &saved.username, &saved.password)?;
        cycle(
            db,
            &folder,
            &format!("{}\n{}", saved.url, saved.username),
            trigger,
        )
        .await
    }
    .await;
    match &result {
        Ok(()) => {
            db.sync
                .set_status(json!({"state": "idle", "lastSyncAt": now(), "error": null}));
            db.originals.wake.notify_one();
            db.originals.previews_wake.notify_one();
        }
        Err(error) => {
            eprintln!("Sync failed: {error}");
            db.sync
                .set_status(json!({"state": "error", "error": error.to_string()}));
        }
    }
    result
}

/// Reads the folder on start, then uploads a few seconds after a change, at most once per
/// [`CHANGE_GAP`]. Runs until dropped.
pub(crate) async fn watch(db: Database) {
    let mut trigger = Some(Trigger::Full);
    let mut retry_at: Option<Instant> = None;
    let mut last_run: Option<Instant> = None;
    loop {
        // After a failure, local changes wait for the retry instead of failing again at once.
        if trigger.is_none()
            && retry_at.is_none()
            && last_run.is_none_or(|at| at.elapsed() >= CHANGE_GAP)
            && db.sync.due()
        {
            trigger = Some(Trigger::Change);
        }
        if trigger.is_none() && retry_at.is_some_and(|at| Instant::now() >= at) {
            trigger = Some(Trigger::Full);
        }
        if let Some(current) = trigger.take() {
            last_run = Some(Instant::now());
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
    if let Err(error) = run(db, Trigger::Change).await {
        eprintln!("Cannot upload the last changes before closing: {error}");
    }
}

#[cfg(test)]
pub(crate) mod tests;
