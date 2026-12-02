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

// ---- Stored state ------------------------------------------------------------------------

struct Stored {
    data: Option<String>,
    at: String,
    /// 1 applied, 0 waiting, 2 set aside (see the `0022` migration), 3 removed with its site.
    applied: i64,
}

fn stored(tx: &Connection) -> Result<HashMap<(String, String), Stored>> {
    stored_kinds(tx, &KINDS.iter().copied().collect())
}

fn stored_kinds(
    tx: &Connection,
    kinds: &HashSet<&str>,
) -> Result<HashMap<(String, String), Stored>> {
    let mut statement = tx.prepare(&format!(
        "SELECT kind, record_key, data, changed_at, applied FROM sync_records WHERE kind IN ({})",
        vec!["?"; kinds.len()].join(",")
    ))?;
    let mut found = HashMap::new();
    read_stored(
        statement.query(rusqlite::params_from_iter(kinds))?,
        &mut found,
    )?;
    Ok(found)
}

/// The stored records of [`FILE_KINDS`] whose key starts with one of `files`.
fn stored_files(tx: &Connection, files: &[String]) -> Result<HashMap<(String, String), Stored>> {
    // A key is a compact JSON list, so the hash's closing quote is followed by `,` or `]`,
    // both sorting below `~`.
    let mut statement = tx.prepare(
        "SELECT kind, record_key, data, changed_at, applied FROM sync_records
         WHERE kind = ?1 AND record_key > ?2 AND record_key < ?2 || '~'",
    )?;
    let mut found = HashMap::new();
    for sha in files {
        let prefix = format!(
            "[{}",
            serde_json::to_string(sha).expect("strings serialize")
        );
        for kind in FILE_KINDS {
            read_stored(statement.query(params![kind, prefix])?, &mut found)?;
        }
    }
    Ok(found)
}

fn read_stored(
    mut rows: rusqlite::Rows,
    found: &mut HashMap<(String, String), Stored>,
) -> Result<()> {
    while let Some(r) = rows.next()? {
        found.insert(
            (r.get(0)?, r.get(1)?),
            Stored {
                data: r.get(2)?,
                at: r.get(3)?,
                applied: r.get(4)?,
            },
        );
    }
    Ok(())
}

fn save(
    tx: &Transaction,
    (kind, key): &(String, String),
    data: Option<&str>,
    at: &str,
    applied: bool,
) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(kind, record_key) DO UPDATE SET data = excluded.data, changed_at = excluded.changed_at, applied = excluded.applied",
    )?
    .execute(params![kind, key, data, at, applied])?;
    Ok(())
}

/// What a stamp writes: records to save (`None` marks a deletion) and `applied` flags to set.
#[derive(Default)]
struct Changes {
    saves: Vec<((String, String), Option<String>)>,
    flags: Vec<((String, String), bool)>,
}

/// Compares the `dirty` records with the stored ones. Only reads, so it runs on sync's own
/// connection; call it inside one transaction, or a file removed midway looks deleted.
fn compare(c: &Connection, dirty: &Dirty) -> Result<Changes> {
    let mut changes = Changes::default();
    if dirty.is_empty() {
        return Ok(changes);
    }
    let device = Device::load_sharing(c)?;
    let whole: HashSet<&str> = dirty
        .kinds
        .iter()
        .copied()
        .filter(|kind| !FILE_KINDS.contains(kind))
        .collect();
    let local = export_kinds(c, &device, &whole, None)?;
    let known = stored_kinds(c, &whole)?;
    diff(&device, &local, &known, &mut changes)?;
    let mut files: Vec<String> = match &dirty.files {
        Some(files) => files.iter().cloned().collect(),
        None => every_file(c)?,
    };
    files.retain(|sha| device.shares(sha));
    let kinds = FILE_KINDS.iter().copied().collect();
    for batch in files.chunks(FILE_BATCH) {
        let list = serde_json::to_string(batch).expect("strings serialize");
        let local = export_kinds(c, &device, &kinds, Some(&list))?;
        let known = stored_files(c, batch)?;
        diff(&device, &local, &known, &mut changes)?;
    }
    Ok(changes)
}

/// Files compared at once, so comparing every file holds a few hundred files' records at a time.
const FILE_BATCH: usize = 256;

/// Every file with local or applied stored records of [`FILE_KINDS`].
fn every_file(c: &Connection) -> Result<Vec<String>> {
    let mut statement = c.prepare(&format!(
        "SELECT sha256 FROM files UNION SELECT sha256 FROM wd14_results UNION SELECT sha256 FROM trash
         UNION SELECT json_extract(record_key, '$[0]') FROM sync_records
           WHERE kind IN ({}) AND applied = 1 AND data IS NOT NULL",
        vec!["?"; FILE_KINDS.len()].join(",")
    ))?;
    let files = statement
        .query_map(rusqlite::params_from_iter(FILE_KINDS), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(files)
}

/// Adds to `changes` how `local` records differ from the `known` ones of the same scope.
fn diff(
    device: &Device,
    local: &Records,
    known: &HashMap<(String, String), Stored>,
    changes: &mut Changes,
) -> Result<()> {
    for (id, data) in local {
        match known.get(id) {
            Some(Stored {
                data: Some(old),
                applied,
                ..
            }) if old == data => {
                if *applied != 1 {
                    changes.flags.push((id.clone(), true));
                }
            }
            _ => changes.saves.push((id.clone(), Some(data.clone()))),
        }
    }
    for (id, record) in known {
        if local.contains_key(id) || record.data.is_none() || record.applied != 1 {
            continue;
        }
        let key_parts = parts(&id.1)?;
        if POST_KINDS.contains(&id.0.as_str())
            && device
                .sites
                .own_post_key(&key_parts)
                .is_some_and(|own| local.contains_key(&(id.0.clone(), own)))
        {
            continue;
        }
        if device.holds(&id.0, &key_parts) {
            changes.saves.push((id.clone(), None));
        } else {
            // The file or site went away; the record stays for the devices that still have it.
            changes.flags.push((id.clone(), false));
        }
    }
    Ok(())
}

/// When a favorite choice was made, in the one format whose text sorts in time order.
fn chosen_at(data: &Value) -> Option<&str> {
    let at = data.get("changedAt")?.as_str()?;
    let time = time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339);
    (iso_millis(SystemTime::from(time.ok()?)) == at).then_some(at)
}

/// The change time of a record written or imported at `at`. A favorite choice keeps the time it
/// was made: one that comes late, from a device long offline or a backup, must not undo a later
/// one.
fn change_time(kind: &str, data: Option<&str>, at: &str) -> String {
    if let ("favorite_choice", Some(raw)) = (kind, data) {
        // A choice that cannot be read is reported when it is applied, and waits.
        if let Some(made) = json_text(raw, "sync record")
            .ok()
            .as_ref()
            .and_then(chosen_at)
        {
            return made.to_owned();
        }
    }
    at.to_owned()
}

/// Stamps `changes` with `at`. Returns whether any record changed.
fn write(c: &mut Connection, at: &str, changes: Changes) -> Result<bool> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (id, data) in &changes.saves {
        let at = change_time(&id.0, data.as_deref(), at);
        save(&tx, id, data.as_deref(), &at, true)?;
    }
    for (id, applied) in &changes.flags {
        tx.execute(
            "UPDATE sync_records SET applied = ?3 WHERE kind = ?1 AND record_key = ?2",
            params![id.0, id.1, applied],
        )?;
    }
    tx.commit()?;
    Ok(!changes.saves.is_empty())
}

struct Remote {
    kind: String,
    key: String,
    data: Option<String>,
    at: String,
}

/// Why a snapshot cannot be read.
enum Unreadable {
    Damaged,
    Newer,
}

// The data stays text until each record is read, so the whole snapshot never exists as a tree.
#[derive(serde::Deserialize)]
struct SnapshotRecord {
    kind: String,
    key: Vec<String>,
    #[serde(default)]
    data: Option<Box<RawValue>>,
    at: String,
}

/// Records already read before a snapshot turns out damaged are discarded with the
/// transaction that staged them.
const STAGE: &str =
    "CREATE TEMP TABLE IF NOT EXISTS incoming (kind TEXT NOT NULL, record_key TEXT NOT NULL,
    data TEXT, changed_at TEXT NOT NULL, PRIMARY KEY (kind, record_key));
    DELETE FROM temp.incoming;";

fn remote(record: SnapshotRecord) -> std::result::Result<Remote, Unreadable> {
    let at =
        time::OffsetDateTime::parse(&record.at, &time::format_description::well_known::Rfc3339)
            .map_err(|_| Unreadable::Damaged)?;
    // One format keeps the text comparison in `merge` in time order, and a time in the
    // future cannot outrank every later change.
    let at = iso_millis(SystemTime::from(at).min(SystemTime::now()));
    // The text stays as written: parsing it again could round a float and make equal
    // data look different. Valid JSON that starts with `{` is an object.
    let data = match record.data {
        None => None,
        Some(raw) if raw.get().starts_with('{') => Some(Box::<str>::from(raw).into_string()),
        Some(_) => return Err(Unreadable::Damaged),
    };
    let parts: Vec<&str> = record.key.iter().map(String::as_str).collect();
    Ok(Remote {
        kind: record.kind,
        key: key(&parts),
        data,
        at,
    })
}

/// Why streaming stopped: the snapshot itself, or the code receiving its records.
enum Stop {
    Unreadable(Unreadable),
    Sink(Error),
}

/// Reads a snapshot one record at a time, so a large one is never held in memory whole.
struct Stream<'a> {
    sink: &'a mut dyn FnMut(Remote) -> Result<()>,
    stop: &'a mut Option<Stop>,
}

impl<'de> serde::de::Visitor<'de> for Stream<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a GoonCave snapshot")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<(), A::Error> {
        use serde::de::Error as _;
        let mut format = false;
        while let Some(name) = map.next_key::<String>()? {
            match name.as_str() {
                "format" => {
                    // A newer format may store records differently; only its version can tell.
                    match map.next_value::<Value>()?.as_u64() {
                        Some(FORMAT) => format = true,
                        Some(newer) if newer > FORMAT => {
                            *self.stop = Some(Stop::Unreadable(Unreadable::Newer));
                            return Err(A::Error::custom("newer format"));
                        }
                        _ => return Err(A::Error::custom("unknown format")),
                    }
                }
                // Every snapshot written by GoonCave states its format before its records;
                // skipping records read first would lose them when this device writes back.
                "records" if !format => return Err(A::Error::custom("records before format")),
                "records" => {
                    map.next_value_seed(RecordList {
                        sink: &mut *self.sink,
                        stop: &mut *self.stop,
                    })?;
                }
                _ => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }
        if format {
            Ok(())
        } else {
            Err(A::Error::custom("missing format"))
        }
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Stream<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

struct RecordList<'a> {
    sink: &'a mut dyn FnMut(Remote) -> Result<()>,
    stop: &'a mut Option<Stop>,
}

impl<'de> serde::de::Visitor<'de> for RecordList<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a list of records")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<(), A::Error> {
        use serde::de::Error as _;
        while let Some(record) = seq.next_element::<SnapshotRecord>()? {
            let record = remote(record).map_err(|_| A::Error::custom("invalid record"))?;
            if let Err(error) = (self.sink)(record) {
                *self.stop = Some(Stop::Sink(error));
                return Err(A::Error::custom("stopped"));
            }
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for RecordList<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

/// Hands every record of a gzip snapshot to `sink`, in file order.
fn parse_each(
    bytes: &[u8],
    sink: &mut dyn FnMut(Remote) -> Result<()>,
) -> std::result::Result<(), Stop> {
    use serde::de::DeserializeSeed;
    let mut stop = None;
    let reader = BufReader::new(GzDecoder::new(bytes).take(MAX_SNAPSHOT_BYTES + 1));
    let mut deserializer = serde_json::Deserializer::from_reader(reader);
    let result = Stream {
        sink,
        stop: &mut stop,
    }
    .deserialize(&mut deserializer)
    .and_then(|()| deserializer.end());
    match (result, stop) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(stop)) => Err(stop),
        (Err(error), None) => {
            eprintln!("Cannot read the sync file: {error}");
            Err(Stop::Unreadable(Unreadable::Damaged))
        }
    }
}

#[cfg(test)]
fn parse(bytes: &[u8]) -> std::result::Result<Vec<Remote>, Unreadable> {
    let mut records = Vec::new();
    parse_each(bytes, &mut |record| {
        records.push(record);
        Ok(())
    })
    .map_err(|stop| match stop {
        Stop::Unreadable(reason) => reason,
        Stop::Sink(_) => unreachable!("collecting cannot fail"),
    })?;
    Ok(records)
}

/// Adds a record to the staged set; a repeated key keeps its first record.
fn stage(tx: &Connection, record: &Remote) -> Result<()> {
    tx.prepare_cached(
        "INSERT OR IGNORE INTO temp.incoming (kind, record_key, data, changed_at) VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![record.kind, record.key, record.data, record.at])?;
    Ok(())
}

/// A staged record is newer than the stored one with its key.
const NEWER: &str = "(i.changed_at, coalesce(i.data, '')) > (s.changed_at, coalesce(s.data, ''))";
const STAGED: &str =
    "temp.incoming i LEFT JOIN sync_records s ON s.kind = i.kind AND s.record_key = i.record_key";

/// Whether the staged set lacks something this device has.
fn staged_behind(c: &Connection) -> Result<bool> {
    const JOIN: &str =
        "temp.incoming i JOIN sync_records s ON s.kind = i.kind AND s.record_key = i.record_key";
    let local: i64 = c.query_row("SELECT COUNT(*) FROM sync_records", [], |r| r.get(0))?;
    let matched: i64 = c.query_row(&format!("SELECT COUNT(*) FROM {JOIN}"), [], |r| r.get(0))?;
    let older: bool = c.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {JOIN} WHERE NOT {NEWER} AND (s.changed_at <> i.changed_at OR s.data IS NOT i.data))"),
        [],
        |r| r.get(0),
    )?;
    // Fewer matches than stored records means the staged set lacks some.
    Ok(older || matched < local)
}

/// Keeps every staged record newer than the stored one, waiting to be applied. Returns whether
/// the staged set lacks something this device has.
fn merge_staged(tx: &Connection) -> Result<bool> {
    let behind = staged_behind(tx)?;
    tx.execute(
        &format!("INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
            SELECT i.kind, i.record_key, i.data, i.changed_at, 0 FROM {STAGED} WHERE s.kind IS NULL OR {NEWER}
            ON CONFLICT(kind, record_key) DO UPDATE SET data = excluded.data, changed_at = excluded.changed_at, applied = 0"),
        [],
    )?;
    tx.execute("DELETE FROM temp.incoming", [])?;
    Ok(behind)
}

/// The records of a snapshot from the folder (none when the folder has none yet) newer than the
/// stored ones, and whether the folder lacks some of this device's records. The snapshot is
/// staged in this connection's temp database a record at a time, so only the newer records are
/// held in memory. Writes nothing else, so it runs on sync's own connection.
fn newer_than_stored(
    c: &Connection,
    bytes: Option<&[u8]>,
) -> Result<std::result::Result<(Vec<Remote>, bool), Unreadable>> {
    c.execute_batch(STAGE)?;
    let parsed = bytes.map_or(Ok(()), |bytes| {
        parse_each(bytes, &mut |record| stage(c, &record))
    });
    let result = match parsed {
        Ok(()) => {
            let behind = staged_behind(c)?;
            let mut statement = c.prepare(&format!(
                "SELECT i.kind, i.record_key, i.data, i.changed_at FROM {STAGED} WHERE s.kind IS NULL OR {NEWER}"
            ))?;
            let newer = statement
                .query_map([], |r| {
                    Ok(Remote {
                        kind: r.get(0)?,
                        key: r.get(1)?,
                        data: r.get(2)?,
                        at: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Ok((newer, behind)))
        }
        Err(Stop::Unreadable(reason)) => Ok(Err(reason)),
        Err(Stop::Sink(error)) => Err(error),
    };
    c.execute("DELETE FROM temp.incoming", [])?;
    result
}

fn save_newer(c: &mut Connection, newer: Vec<Remote>) -> Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for record in newer {
        save(
            &tx,
            &(record.kind, record.key),
            record.data.as_deref(),
            &record.at,
            false,
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn snapshot(c: &Connection) -> Result<Vec<u8>> {
    let mut statement = c.prepare(
        "SELECT kind, record_key, data, changed_at FROM sync_records ORDER BY kind, record_key",
    )?;
    let mut rows = statement.query([])?;
    let mut pack = Pack::new()?;
    while let Some(r) = rows.next()? {
        pack.push(
            &r.get::<_, String>(0)?,
            &r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?.as_deref(),
            &r.get::<_, String>(3)?,
        )?;
    }
    pack.finish()
}

/// Writes a snapshot record by record, so a large library is never held as one JSON tree.
struct Pack {
    // Each record is many tiny writes; the encoder is slow at those.
    out: std::io::BufWriter<GzEncoder<Vec<u8>>>,
    first: bool,
}

#[derive(serde::Serialize)]
struct PackedRecord<'a> {
    at: &'a str,
    data: Option<&'a RawValue>,
    key: &'a RawValue,
    kind: &'a str,
}

impl Pack {
    fn new() -> Result<Self> {
        let mut out = std::io::BufWriter::with_capacity(
            1 << 16,
            // Level 3 takes a third of the default's time for a file about 10% larger.
            GzEncoder::new(Vec::new(), Compression::new(3)),
        );
        write!(out, r#"{{"format":{FORMAT},"records":["#)?;
        Ok(Self { out, first: true })
    }

    /// `key` and `data` are stored JSON text; text that is not JSON fails instead of producing
    /// a damaged snapshot.
    fn push(&mut self, kind: &str, key: &str, data: Option<&str>, at: &str) -> Result<()> {
        let json = |raw, what| {
            serde_json::from_str::<&RawValue>(raw)
                .map_err(|e| Error::Storage(format!("invalid {what}: {e}")))
        };
        let record = PackedRecord {
            at,
            data: data.map(|raw| json(raw, "sync record")).transpose()?,
            key: json(key, "sync key")?,
            kind,
        };
        if !std::mem::take(&mut self.first) {
            self.out.write_all(b",")?;
        }
        serde_json::to_writer(&mut self.out, &record).map_err(|e| Error::Storage(e.to_string()))
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        self.out.write_all(b"]}")?;
        let encoder = self
            .out
            .into_inner()
            .map_err(|e| Error::Storage(e.error().to_string()))?;
        Ok(encoder.finish()?)
    }
}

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
    // A dropped savepoint rolls back, so a record that fails leaves nothing half written.
    let point = tx.savepoint()?;
    let mut thumbnails = Vec::new();
    let applied = data
        .map(|raw| json_text(&raw, "sync record"))
        .transpose()
        .and_then(|data| {
            let parts = parts(key)?;
            apply(&point, device, kind, &parts, data.as_ref(), &mut thumbnails)
        });
    match applied {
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

// ---- Manual backups ----------------------------------------------------------------------

/// Imports a backup file as changes made now, so its records win over what this device and
/// the folder hold. Deletion markers are dropped: an import adds and updates, and never deletes.
/// Records of files this device lacks wait for them.
pub(crate) fn import_backup(c: &mut Connection, job: &Job, bytes: &[u8]) -> Result<Value> {
    // The folder lacks these records now, so its snapshot must be read and merged again.
    job.set_in_step("", None);
    let at = now();
    let staged = (|| {
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| Stop::Sink(e.into()))?;
        tx.execute_batch(STAGE).map_err(|e| Stop::Sink(e.into()))?;
        parse_each(bytes, &mut |record| match record.data {
            Some(_) => {
                let at = change_time(&record.kind, record.data.as_deref(), &at);
                stage(&tx, &Remote { at, ..record })
            }
            None => Ok(()),
        })?;
        merge_staged(&tx).map_err(Stop::Sink)?;
        tx.commit().map_err(|e| Stop::Sink(e.into()))
    })();
    match staged {
        Ok(()) => {}
        Err(Stop::Sink(error)) => return Err(error),
        Err(Stop::Unreadable(Unreadable::Damaged)) => return Err(Error::Invalid("This file is not a GoonCave backup, or it is damaged.".into())),
        Err(Stop::Unreadable(Unreadable::Newer)) => return Err(Error::Invalid("This backup comes from a newer GoonCave. Update GoonCave on this device, then import it again.".into())),
    }
    applied_and_waiting(c, job)
}

/// Takes records brought in by hand as changes made now, like [`import_backup`].
pub(crate) fn take(c: &mut Connection, job: &Job, records: Records) -> Result<Value> {
    // The folder lacks these records now, so its snapshot must be read and merged again.
    job.set_in_step("", None);
    let at = now();
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(STAGE)?;
    for ((kind, key), data) in records {
        let at = change_time(&kind, Some(&data), &at);
        stage(
            &tx,
            &Remote {
                kind,
                key,
                data: Some(data),
                at,
            },
        )?;
    }
    merge_staged(&tx)?;
    tx.commit()?;
    applied_and_waiting(c, job)
}

fn applied_and_waiting(c: &mut Connection, job: &Job) -> Result<Value> {
    let applied = apply_pending(c, job)?;
    let waiting: i64 = c.query_row(crate::files::WAITING_BY_CAUSE, [], |r| r.get(0))?;
    Ok(json!({"applied": applied, "waiting": waiting}))
}

/// Every shared record of this device as a backup file, with the time of its last known change.
pub(crate) fn backup_file(c: &Connection) -> Result<Vec<u8>> {
    let device = Device::load(c)?;
    let local = export(c, &device)?;
    let known = stored(c)?;
    let at = now();
    let mut records: Vec<(&(String, String), &String, &str)> = local
        .iter()
        .map(|(id, data)| {
            let when = match known.get(id) {
                Some(Stored {
                    data: Some(old),
                    at: stamped,
                    ..
                }) if old == data => stamped.as_str(),
                _ => at.as_str(),
            };
            (id, data, when)
        })
        .collect();
    let mut removed = HashSet::new();
    for ((kind, key), record) in &known {
        if kind == "file" && record.applied == 3 {
            removed.extend(parts(key)?.into_iter().next());
        }
    }
    removed.retain(|sha| !device.files.contains_key(sha));
    // Records waiting for a file this device lacks still belong to the library; those of a file
    // removed with its site do not, and an import would bring the file back.
    for (id, record) in &known {
        let Some(data) = record.data.as_ref() else {
            continue;
        };
        if record.applied == 1 || local.contains_key(id) {
            continue;
        }
        if FILE_KINDS.contains(&id.0.as_str())
            && parts(&id.1)?
                .first()
                .is_some_and(|sha| removed.contains(sha))
        {
            continue;
        }
        records.push((id, data, record.at.as_str()));
    }
    records.sort_by(|a, b| a.0.cmp(b.0));
    let mut pack = Pack::new()?;
    for ((kind, key), data, at) in records {
        pack.push(kind, key, Some(data), at)?;
    }
    pack.finish()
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

// ---- Routes ------------------------------------------------------------------------------

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route(
            "/sync/settings",
            get(get_settings).put(put_settings).delete(disconnect),
        )
        .route("/sync/status", get(status))
        .route("/sync/now", post(sync_now))
}

fn public(saved: Option<&Saved>) -> Value {
    match saved {
        Some(saved) => {
            json!({"url": saved.url, "username": saved.username, "hasPassword": !saved.password.is_empty()})
        }
        None => json!({"url": null, "username": null, "hasPassword": false}),
    }
}

async fn get_settings(State(db): State<Database>) -> Result<Json<Value>> {
    let saved = db.call(|c| connection(c)).await?;
    Ok(Json(public(saved.as_ref())))
}

/// The saved password, only for the server it was saved for: a new address must not receive it.
fn saved_password(previous: Option<&Saved>, url: &str) -> String {
    previous
        .filter(|p| crate::booru_http::same_origin(&p.url, url))
        .map(|p| p.password.clone())
        .unwrap_or_default()
}

/// Connects a folder. The password may be left out to keep the saved one on the same server. The
/// folder is checked before anything is saved.
async fn put_settings(State(db): State<Database>, body: axum::body::Bytes) -> Result<Json<Value>> {
    let invalid =
        || Error::Invalid("Send the folder address, a user name and optionally a password.".into());
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let url = body["url"]
        .as_str()
        .filter(|u| !u.trim().is_empty() && u.len() <= 2048)
        .ok_or_else(invalid)?
        .trim()
        .to_owned();
    let username = body["username"]
        .as_str()
        .filter(|u| u.len() <= 512)
        .ok_or_else(invalid)?
        .to_owned();
    let previous = db.call(|c| connection(c)).await?;
    let password = match body.get("password") {
        None | Some(Value::Null) => saved_password(previous.as_ref(), &url),
        Some(Value::String(p)) if p.len() <= 512 => p.clone(),
        _ => return Err(invalid()),
    };
    let folder = Folder::new(&url, &username, &password)?;
    folder.create_folder(FOLDER).await?;
    let saved = Saved {
        url,
        username,
        password,
    };
    // The same address can hold another folder for another user.
    let moved = previous
        .as_ref()
        .is_none_or(|p| p.url != saved.url || p.username != saved.username);
    let value = json!({"url": saved.url, "username": saved.username, "password": saved.password});
    let running = db.sync.running.lock().await;
    db.call(move |c| {
        let tx = c.transaction()?;
        write_setting(&tx, CONNECTION_KEY, &value)?;
        // Another folder starts from what it holds, not from what the old one held. Records
        // still waiting for their files (an import, for one) are kept.
        if moved {
            tx.execute("DELETE FROM sync_records WHERE applied = 1", [])?;
            tx.execute("DELETE FROM sync_folder_originals", [])?;
            tx.execute(
                "DELETE FROM user_settings WHERE user_id = ?1 AND key = ?2",
                params![OWNER_ID, BACKUP_KEY],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    drop(running);
    db.sync.wake.notify_one();
    Ok(Json(public(Some(&saved))))
}

async fn disconnect(State(db): State<Database>) -> Result<Json<Value>> {
    let _running = db.sync.running.lock().await;
    db.call(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "DELETE FROM user_settings WHERE user_id = ?1 AND key IN (?2, ?3)",
            params![OWNER_ID, CONNECTION_KEY, BACKUP_KEY],
        )?;
        tx.execute("DELETE FROM sync_records WHERE applied = 1", [])?;
        tx.execute("DELETE FROM sync_folder_originals", [])?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    db.sync
        .set_status(json!({"state": "off", "lastSyncAt": null, "error": null}));
    Ok(Json(public(None)))
}

async fn status(State(db): State<Database>) -> Json<Value> {
    Json(db.sync.snapshot())
}

async fn sync_now(State(db): State<Database>) -> Result<Json<Value>> {
    let configured = db.call(|c| connection(c)).await?.is_some();
    if !configured {
        return Err(Error::Invalid(
            "Connect a WebDAV folder first, then sync.".into(),
        ));
    }
    db.sync.wake.notify_one();
    Ok(Json(json!({"status": "queued"})))
}

#[cfg(test)]
pub(crate) mod tests;
