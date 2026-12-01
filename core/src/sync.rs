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
    library::{iso_millis, NOW},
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

/// Each record's data as JSON text. Text is far smaller than a parsed [`Value`], and the
/// default `serde_json` map sorts keys, so equal data always has equal text.
pub(crate) type Records = HashMap<(String, String), String>;

fn add(records: &mut Records, kind: &str, key: String, data: Value) {
    records
        .entry((kind.to_owned(), key))
        .or_insert_with(|| data.to_string());
}

fn json_text(raw: &str, what: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|e| Error::Storage(format!("invalid {what}: {e}")))
}

/// Every shared record this device holds. Copies of one file share a record; the oldest copy
/// (or the latest vote, read mark or source) speaks for them.
pub(crate) fn export(c: &Connection, device: &Device) -> Result<Records> {
    export_kinds(c, device, &KINDS.iter().copied().collect(), None)
}

/// [`export`] limited to `kinds` and, for [`FILE_KINDS`], to `files`: a JSON list of hashes.
fn export_kinds(
    c: &Connection,
    device: &Device,
    kinds: &HashSet<&str>,
    files: Option<&str>,
) -> Result<Records> {
    let mut records = Records::new();
    let sites = &device.sites;
    let joined = "JOIN files f ON f.id = t.file_id JOIN library_folders lf ON lf.id = f.folder_id";
    let only = |column: &str, n: usize| {
        files.map_or("1".to_owned(), |_| {
            format!("{column} IN (SELECT value FROM json_each(?{n}))")
        })
    };
    let scope = || rusqlite::params_from_iter(files);

    if kinds.contains("file") {
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, f.media_type, f.size_bytes, f.width, f.height, CAST(round(f.duration_ms) AS INTEGER), f.phash,
               (SELECT MIN(other.gallery_at) FROM files other WHERE other.sha256 = f.sha256),
               (SELECT MAX(other.raised_at) FROM files other WHERE other.sha256 = f.sha256)
             FROM files f JOIN library_folders lf ON lf.id = f.folder_id WHERE {} ORDER BY f.created_at, f.id",
            only("f.sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let sha: String = r.get(0)?;
            let mut data = json!({"mediaType": r.get::<_, String>(1)?, "sizeBytes": r.get::<_, i64>(2)?,
                "width": r.get::<_, Option<i64>>(3)?, "height": r.get::<_, Option<i64>>(4)?,
                "durationMs": r.get::<_, Option<i64>>(5)?, "phash": r.get::<_, Option<String>>(6)?,
                "galleryAt": r.get::<_, Option<String>>(7)?});
            // Only when set, so the records of files never added again keep their old text.
            if let Some(raised) = r.get::<_, Option<String>>(8)? {
                data["raisedAt"] = raised.into();
            }
            add(&mut records, "file", key(&[&sha]), data);
        }
    }

    if kinds.contains("tag") {
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, t.tag, t.source, t.category, t.score, t.source_url, t.canonical_tag
             FROM file_tags t {joined} WHERE {} ORDER BY f.created_at, f.id",
            only("f.sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let (sha, tag, source): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            add(
                &mut records,
                "tag",
                key(&[&sha, &tag, &sites.share_token(&source)]),
                json!({"category": r.get::<_, String>(3)?,
                "score": r.get::<_, Option<f64>>(4)?, "sourceUrl": r.get::<_, Option<String>>(5)?, "canonical": r.get::<_, String>(6)?}),
            );
        }
    }

    if kinds.contains("suppression") {
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, t.tag, t.created_at FROM file_tag_suppressions t {joined} WHERE {} ORDER BY f.created_at, f.id",
            only("f.sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let (sha, tag): (String, String) = (r.get(0)?, r.get(1)?);
            add(
                &mut records,
                "suppression",
                key(&[&sha, &tag]),
                json!({"createdAt": r.get::<_, String>(2)?}),
            );
        }
    }

    if kinds.contains("vote") {
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, t.score, t.last_vote_at FROM file_votes t {joined} WHERE {} ORDER BY t.last_vote_at DESC",
            only("f.sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let sha: String = r.get(0)?;
            add(
                &mut records,
                "vote",
                key(&[&sha]),
                json!({"score": r.get::<_, i64>(1)?, "lastVoteAt": r.get::<_, String>(2)?}),
            );
        }
    }

    if kinds.contains("source") {
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, t.provider, t.cached_hit, t.score, t.source_url, t.thumb_url, t.results, t.created_at, t.completed_at
             FROM provider_runs t {joined} WHERE t.status = 'COMPLETED' AND {} ORDER BY t.completed_at DESC, t.created_at DESC",
            only("f.sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let (sha, provider): (String, String) = (r.get(0)?, r.get(1)?);
            add(
                &mut records,
                "source",
                key(&[&sha, &provider]),
                json!({"cachedHit": r.get::<_, bool>(2)?,
                "score": r.get::<_, Option<f64>>(3)?, "sourceUrl": r.get::<_, Option<String>>(4)?,
                "thumbUrl": r.get::<_, Option<String>>(5)?, "results": r.get::<_, Option<String>>(6)?,
                "createdAt": r.get::<_, String>(7)?, "completedAt": r.get::<_, Option<String>>(8)?}),
            );
        }
    }

    if kinds.contains("relation") {
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, t.source, t.remote_id, t.parent_id, t.has_children, t.pool_ids
             FROM file_post_relations t {joined} WHERE {} ORDER BY f.created_at, f.id",
            only("f.sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let (sha, source): (String, String) = (r.get(0)?, r.get(1)?);
            add(
                &mut records,
                "relation",
                key(&[&sha, &sites.share_token(&source)]),
                json!({"remoteId": r.get::<_, String>(2)?,
                "parentId": r.get::<_, Option<String>>(3)?, "hasChildren": r.get::<_, bool>(4)?, "poolIds": r.get::<_, Option<String>>(5)?}),
            );
        }
    }

    for (kind, scope) in [("read_file", "file"), ("opened_file", "opened")] {
        if !kinds.contains(kind) {
            continue;
        }
        let mut s = c.prepare(&format!(
            "SELECT f.sha256, m.read_at FROM read_marks m JOIN files f ON f.id = m.item_key
             JOIN library_folders lf ON lf.id = f.folder_id
             WHERE m.scope = '{scope}' AND m.user_id = ?1 AND {} ORDER BY m.read_at DESC",
            only("f.sha256", 2)
        ))?;
        let mut rows = s.query(rusqlite::params_from_iter(
            std::iter::once(OWNER_ID).chain(files.iter().cloned()),
        ))?;
        while let Some(r) = rows.next()? {
            let sha: String = r.get(0)?;
            add(
                &mut records,
                kind,
                key(&[&sha]),
                json!({"readAt": r.get::<_, String>(1)?}),
            );
        }
    }

    if kinds.contains("read_post") {
        let mut s = c.prepare(
            "SELECT item_key, read_at, post FROM read_marks WHERE scope = 'post' AND user_id = ?1",
        )?;
        let mut rows = s.query([OWNER_ID])?;
        while let Some(r) = rows.next()? {
            let item: String = r.get(0)?;
            // A mark of a site deleted here is left behind; nothing on another device can match it.
            let Some((site, remote)) = item
                .split_once(':')
                .and_then(|(site, remote)| Some((sites.share_id(site)?, remote.to_owned())))
            else {
                continue;
            };
            let mut data = json!({"readAt": r.get::<_, String>(1)?});
            if let Some(post) = r.get::<_, Option<String>>(2)? {
                data["post"] = serde_json::from_str(&post).map_err(|e| {
                    Error::Storage(format!("Invalid saved history post {item}: {e}"))
                })?;
            }
            add(&mut records, "read_post", key(&[&site, &remote]), data);
        }
    }

    if kinds.contains("pool") {
        for pool in crate::subscription_store::pools(c)? {
            // Like a read mark, a pool of a site deleted here is left behind.
            let Some(site) = sites.share_id(&pool.site_id) else {
                continue;
            };
            add(
                &mut records,
                "pool",
                key(&[&site, &pool.pool_id]),
                json!({"siteName": pool.site_name, "name": pool.name,
                "postCount": pool.post_count, "coverUrl": pool.cover_url}),
            );
        }
    }

    if kinds.contains("favorite_choice") {
        let mut s = c.prepare(
            "SELECT site_id, remote_id, choice, changed_at FROM favorite_choices WHERE user_id = ?1",
        )?;
        let mut rows = s.query([OWNER_ID])?;
        while let Some(r) = rows.next()? {
            let Some(site) = sites.share_id(&r.get::<_, String>(0)?) else {
                continue;
            };
            add(
                &mut records,
                "favorite_choice",
                key(&[&site, &r.get::<_, String>(1)?]),
                json!({"choice": r.get::<_, String>(2)?, "changedAt": r.get::<_, String>(3)?}),
            );
        }
    }

    if kinds.contains("favorite") {
        let mut s = c.prepare(
            "SELECT fav.provider, fav.remote_id, fav.source_url, fav.file_url, fav.created_at,
               (SELECT f.sha256 FROM files f WHERE f.path = fav.file_path ORDER BY f.created_at LIMIT 1)
             FROM favorite_items fav WHERE fav.user_id = ?1",
        )?;
        let mut rows = s.query([OWNER_ID])?;
        while let Some(r) = rows.next()? {
            let (provider, remote): (String, String) = (r.get(0)?, r.get(1)?);
            add(
                &mut records,
                "favorite",
                key(&[&sites.share_token(&provider), &remote]),
                json!({"sourceUrl": r.get::<_, Option<String>>(2)?,
                "fileUrl": r.get::<_, Option<String>>(3)?, "createdAt": r.get::<_, String>(4)?, "sha256": r.get::<_, Option<String>>(5)?}),
            );
        }
    }

    if kinds.contains("setting") {
        let mut s = c.prepare("SELECT key, value FROM user_settings WHERE user_id = ?1")?;
        let mut rows = s.query([OWNER_ID])?;
        while let Some(r) = rows.next()? {
            let name: String = r.get(0)?;
            if SHARED_SETTINGS.contains(&name.as_str()) {
                let mut value = json_text(&r.get::<_, String>(1)?, &format!("setting {name}"))?;
                if name == crate::duplicate_policy::SETTINGS_KEY {
                    preferred_sites(&mut value, |token| Some(sites.share_token(token)));
                }
                add(
                    &mut records,
                    "setting",
                    key(&[&name]),
                    json!({"value": value}),
                );
            }
        }
    }

    if kinds.contains("site") {
        let mut s = c.prepare(
            "SELECT name, engine, base_url, is_preset, preset_key, enabled, sort_order FROM user_booru_sites WHERE user_id = ?1",
        )?;
        let mut rows = s.query([OWNER_ID])?;
        while let Some(r) = rows.next()? {
            let site = SiteRow {
                id: String::new(),
                preset: r.get(4)?,
                base: r.get(2)?,
            };
            add(
                &mut records,
                "site",
                key(&[&Sites::shared(&site)]),
                json!({"name": r.get::<_, String>(0)?, "engine": r.get::<_, String>(1)?,
                "baseUrl": site.base, "isPreset": r.get::<_, bool>(3)?, "presetKey": site.preset,
                "enabled": r.get::<_, bool>(5)?, "sortOrder": r.get::<_, i64>(6)?}),
            );
        }
    }

    if kinds.contains("alias") {
        let mut s =
            c.prepare("SELECT antecedent, consequent FROM tag_aliases WHERE source = 'custom'")?;
        let mut rows = s.query([])?;
        while let Some(r) = rows.next()? {
            let antecedent: String = r.get(0)?;
            add(
                &mut records,
                "alias",
                key(&[&antecedent]),
                json!({"consequent": r.get::<_, String>(1)?}),
            );
        }
    }

    if kinds.contains("wd14") {
        let mut s = c.prepare(&format!(
            "SELECT sha256, model, results FROM wd14_results WHERE {}",
            only("sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let (sha, model): (String, String) = (r.get(0)?, r.get(1)?);
            add(
                &mut records,
                "wd14",
                key(&[&sha, &model]),
                json!({"results": r.get::<_, String>(2)?}),
            );
        }
    }

    if kinds.contains("trash") {
        let mut s = c.prepare(&format!(
            "SELECT sha256, trashed_at FROM trash WHERE {}",
            only("sha256", 1)
        ))?;
        let mut rows = s.query(scope())?;
        while let Some(r) = rows.next()? {
            let sha: String = r.get(0)?;
            add(
                &mut records,
                "trash",
                key(&[&sha]),
                json!({"trashedAt": r.get::<_, String>(1)?}),
            );
        }
    }
    Ok(records)
}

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
fn change_time(kind: &str, data: Option<&str>, at: &str) -> Result<String> {
    if let ("favorite_choice", Some(raw)) = (kind, data) {
        if let Some(made) = chosen_at(&json_text(raw, "sync record")?) {
            return Ok(made.to_owned());
        }
    }
    Ok(at.to_owned())
}

/// Stamps `changes` with `at`. Returns whether any record changed.
fn write(c: &mut Connection, at: &str, changes: Changes) -> Result<bool> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (id, data) in &changes.saves {
        let at = change_time(&id.0, data.as_deref(), at)?;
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

fn field<'a>(data: &'a Value, name: &str) -> Result<&'a Value> {
    data.get(name)
        .ok_or_else(|| Error::Remote(format!("A sync record lacks {name}.")))
}

fn text<'a>(data: &'a Value, name: &str) -> Result<&'a str> {
    field(data, name)?
        .as_str()
        .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}.")))
}

fn maybe_text<'a>(data: &'a Value, name: &str) -> Result<Option<&'a str>> {
    match field(data, name)? {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => Err(Error::Remote(format!(
            "A sync record has an invalid {name}."
        ))),
    }
}

fn number(data: &Value, name: &str) -> Result<i64> {
    field(data, name)?
        .as_i64()
        .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}.")))
}

fn maybe_real(data: &Value, name: &str) -> Result<Option<f64>> {
    match field(data, name)? {
        Value::Null => Ok(None),
        value => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}."))),
    }
}

fn flag(data: &Value, name: &str) -> Result<bool> {
    field(data, name)?
        .as_bool()
        .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}.")))
}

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

/// Writes one remote record into the shared tables. Returns `false` when this device lacks the
/// file or site it belongs to; it is tried again on later cycles.
fn apply(
    tx: &Connection,
    device: &Device,
    kind: &str,
    key: &[String],
    data: Option<&Value>,
    freed: &mut Vec<String>,
) -> Result<bool> {
    let part = |i: usize| {
        key.get(i)
            .map(String::as_str)
            .ok_or_else(|| Error::Remote(format!("A {kind} sync record has an invalid key.")))
    };
    let copies = |sha: &str| device.files.get(sha).map(Vec::as_slice).unwrap_or(&[]);
    match kind {
        "site" => {
            // A site added by hand here takes the preset key another device knows it by.
            let local = device.sites.local_id(part(0)?).or_else(|| {
                let base = data?.get("baseUrl")?.as_str()?;
                data?.get("presetKey")?.as_str()?;
                device
                    .sites
                    .0
                    .iter()
                    .find(|s| s.base == base && s.preset.is_none())
                    .map(|s| s.id.clone())
            });
            if let Some(d) = data {
                crate::boorus::validate(d, true)?;
                if maybe_text(d, "presetKey")?.is_some_and(|key| key.len() > 100) {
                    return Err(Error::Remote(
                        "A site sync record has an invalid presetKey.".into(),
                    ));
                }
            }
            match (data, local) {
                // This device cannot ask what to do with downloaded posts, so it keeps them.
                (None, Some(id)) => {
                    if let Some(removed) = crate::site_removal::remove_site(tx, &id, false)? {
                        freed.extend(removed.thumbnails);
                    }
                }
                (None, None) => {}
                // The folder may be written by anyone holding its password: credentials saved
                // here never follow a site to another address or engine.
                (Some(d), Some(id)) => {
                    tx.execute(&format!("UPDATE user_booru_sites SET name = ?1, enabled = ?2, sort_order = ?3,
                        username = CASE WHEN base_url = ?4 AND engine = ?5 THEN username END,
                        api_key = CASE WHEN base_url = ?4 AND engine = ?5 THEN api_key END,
                        session_cookie = CASE WHEN base_url = ?4 AND engine = ?5 THEN session_cookie END,
                        is_preset = CASE WHEN preset_key IS NULL AND ?7 IS NOT NULL THEN ?8 ELSE is_preset END,
                        preset_key = coalesce(preset_key, ?7),
                        base_url = ?4, engine = ?5, updated_at = {NOW} WHERE id = ?6"),
                        params![text(d, "name")?, flag(d, "enabled")?, number(d, "sortOrder")?, text(d, "baseUrl")?, text(d, "engine")?, id,
                            maybe_text(d, "presetKey")?, flag(d, "isPreset")?])?;
                    tx.execute_batch(crate::favorite_library::ADOPT_PRESET_KEYS)?;
                }
                (Some(d), None) => {
                    let count: i64 = tx.query_row(
                        "SELECT count(*) FROM user_booru_sites WHERE user_id = ?1",
                        [OWNER_ID],
                        |r| r.get(0),
                    )?;
                    if count >= crate::boorus::MAX_SITES as i64 {
                        return Err(Error::Remote(format!(
                            "This device already has {} booru sites.",
                            crate::boorus::MAX_SITES
                        )));
                    }
                    tx.execute(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
                        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, {NOW}, {NOW})"),
                        params![uuid::Uuid::new_v4().to_string(), OWNER_ID, text(d, "name")?, text(d, "engine")?, text(d, "baseUrl")?,
                            flag(d, "isPreset")?, maybe_text(d, "presetKey")?, flag(d, "enabled")?, number(d, "sortOrder")?])?;
                }
            }
            Ok(true)
        }
        "setting" => {
            let name = part(0)?;
            if !SHARED_SETTINGS.contains(&name) {
                return Ok(false);
            }
            match data {
                Some(d) => {
                    let mut value = field(d, "value")?.clone();
                    if name == crate::duplicate_policy::SETTINGS_KEY {
                        preferred_sites(&mut value, |token| device.sites.local_token(token));
                    }
                    write_setting(tx, name, &value)?;
                }
                None => {
                    tx.execute(
                        "DELETE FROM user_settings WHERE user_id = ?1 AND key = ?2",
                        params![OWNER_ID, name],
                    )?;
                }
            }
            // Another device chose how matching images are handled; apply it here too.
            if name == crate::duplicate_policy::SETTINGS_KEY {
                crate::duplicate_policy::request(tx, "sync-settings-changed")?;
            }
            Ok(true)
        }
        "alias" => {
            match data {
                Some(d) => {
                    tx.execute("INSERT INTO tag_aliases (antecedent, consequent, source) VALUES (?1, ?2, 'custom')
                        ON CONFLICT(antecedent) DO UPDATE SET consequent = excluded.consequent, source = 'custom'",
                        params![part(0)?, text(d, "consequent")?])?;
                }
                None => {
                    tx.execute(
                        "DELETE FROM tag_aliases WHERE antecedent = ?1 AND source = 'custom'",
                        [part(0)?],
                    )?;
                }
            }
            Ok(true)
        }
        "wd14" => {
            // A result is a cache that local copies may still point at; only new results arrive.
            if let Some(d) = data {
                tx.execute(&format!("INSERT INTO wd14_results (sha256, model, results, updated_at) VALUES (?1, ?2, ?3, {NOW})
                    ON CONFLICT(sha256, model) DO UPDATE SET results = excluded.results, updated_at = excluded.updated_at
                    WHERE wd14_results.results <> excluded.results"),
                    params![part(0)?, part(1)?, text(d, "results")?])?;
            }
            Ok(true)
        }
        "trash" => {
            match data {
                Some(d) => {
                    let at = text(d, "trashedAt")?;
                    // A malformed time would compare as already expired and purge the file.
                    let valid: bool = tx
                        .query_row(
                            "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', ?1) = ?1",
                            [&at],
                            |r| r.get::<_, Option<bool>>(0),
                        )?
                        .unwrap_or(false);
                    if !valid {
                        return Err(Error::Remote(format!(
                            "The trash sync record has an invalid time: {at}"
                        )));
                    }
                    tx.execute(
                        "INSERT INTO trash (sha256, trashed_at) VALUES (?1, ?2)
                        ON CONFLICT(sha256) DO UPDATE SET trashed_at = excluded.trashed_at",
                        params![part(0)?, at],
                    )?;
                }
                None => {
                    tx.execute("DELETE FROM trash WHERE sha256 = ?1", [part(0)?])?;
                }
            }
            Ok(true)
        }
        // A file this device lacks is shown from its metadata until its original is fetched, once
        // the folder or a booru has the original; before that, a tile could not open.
        "file" => match data {
            Some(d) if !device.files.contains_key(part(0)?) => {
                if !device.reachable.contains(part(0)?) {
                    return Ok(false);
                }
                crate::originals::add_remote(tx, part(0)?, d)
            }
            // The latest time the content was added on purpose wins; without one, the oldest
            // date does. Either way every device converges on one Gallery order.
            Some(d) => {
                if let Some(at) = crate::originals::raised_at(part(0)?, d)? {
                    tx.execute(
                        "UPDATE files SET raised_at = ?2, gallery_at = ?2 WHERE sha256 = ?1
                         AND NOT EXISTS (SELECT 1 FROM files r WHERE r.sha256 = ?1 AND r.raised_at >= ?2)",
                        params![part(0)?, at],
                    )?;
                }
                if let Some(at) = crate::originals::gallery_at(part(0)?, d)? {
                    tx.execute(
                        "UPDATE files SET gallery_at = ?2 WHERE sha256 = ?1 AND (gallery_at IS NULL OR gallery_at > ?2)
                         AND NOT EXISTS (SELECT 1 FROM files r WHERE r.sha256 = ?1 AND r.raised_at IS NOT NULL)",
                        params![part(0)?, at],
                    )?;
                }
                Ok(true)
            }
            None => Ok(device.files.contains_key(part(0)?)),
        },
        "tag" => {
            let Some(source) = device.sites.local_token(part(2)?) else {
                return Ok(false);
            };
            let files = copies(part(0)?);
            for (id, _) in files {
                match data {
                    Some(d) => {
                        tx.execute(&format!("INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, score, source_url, created_at, updated_at)
                            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW}, {NOW}) ON CONFLICT(file_id, tag, source) DO UPDATE SET canonical_tag = excluded.canonical_tag,
                            category = excluded.category, score = excluded.score, source_url = excluded.source_url, updated_at = excluded.updated_at"),
                            params![id, part(1)?, text(d, "canonical")?, text(d, "category")?, source, maybe_real(d, "score")?, maybe_text(d, "sourceUrl")?])?;
                    }
                    None => {
                        tx.execute(
                            "DELETE FROM file_tags WHERE file_id = ?1 AND tag = ?2 AND source = ?3",
                            params![id, part(1)?, source],
                        )?;
                    }
                }
            }
            Ok(!files.is_empty() || data.is_none())
        }
        "suppression" => {
            let files = copies(part(0)?);
            for (id, _) in files {
                match data {
                    Some(d) => {
                        tx.execute("INSERT INTO file_tag_suppressions (file_id, tag, created_at) VALUES (?1, ?2, ?3)
                            ON CONFLICT(file_id, tag) DO UPDATE SET created_at = excluded.created_at",
                            params![id, part(1)?, text(d, "createdAt")?])?;
                    }
                    None => {
                        tx.execute(
                            "DELETE FROM file_tag_suppressions WHERE file_id = ?1 AND tag = ?2",
                            params![id, part(1)?],
                        )?;
                    }
                }
            }
            Ok(!files.is_empty() || data.is_none())
        }
        "vote" => {
            let files = copies(part(0)?);
            for (id, _) in files {
                match data {
                    Some(d) => {
                        tx.execute("INSERT INTO file_votes (file_id, score, last_vote_at) VALUES (?1, ?2, ?3)
                            ON CONFLICT(file_id) DO UPDATE SET score = excluded.score, last_vote_at = excluded.last_vote_at",
                            params![id, number(d, "score")?, text(d, "lastVoteAt")?])?;
                    }
                    None => {
                        tx.execute("DELETE FROM file_votes WHERE file_id = ?1", [id])?;
                    }
                }
            }
            Ok(!files.is_empty() || data.is_none())
        }
        "source" => {
            let provider = part(1)?;
            let files = copies(part(0)?);
            for (id, _) in files {
                let Some(d) = data else {
                    tx.execute("DELETE FROM provider_runs WHERE file_id = ?1 AND provider = ?2 AND status = 'COMPLETED'", params![id, provider])?;
                    continue;
                };
                let completed = maybe_text(d, "completedAt")?;
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM provider_runs WHERE file_id = ?1 AND provider = ?2 AND status = 'COMPLETED'
                       AND completed_at IS ?3 AND created_at = ?4)",
                    params![id, provider, completed, text(d, "createdAt")?], |r| r.get(0))?;
                if !exists {
                    tx.execute("INSERT INTO provider_runs (id, file_id, provider, status, cached_hit, score, source_url, thumb_url, results, created_at, completed_at)
                        VALUES (?1, ?2, ?3, 'COMPLETED', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![uuid::Uuid::new_v4().to_string(), id, provider, flag(d, "cachedHit")?, maybe_real(d, "score")?,
                            maybe_text(d, "sourceUrl")?, maybe_text(d, "thumbUrl")?, maybe_text(d, "results")?, text(d, "createdAt")?, completed])?;
                }
            }
            Ok(!files.is_empty() || data.is_none())
        }
        "relation" => {
            let Some(source) = device.sites.local_token(part(1)?) else {
                return Ok(false);
            };
            let files = copies(part(0)?);
            for (id, _) in files {
                match data {
                    Some(d) => {
                        tx.execute(&format!("INSERT INTO file_post_relations (file_id, source, remote_id, parent_id, has_children, pool_ids, updated_at)
                            VALUES (?1, ?2, ?3, ?4, ?5, ?6, {NOW}) ON CONFLICT(file_id, source) DO UPDATE SET remote_id = excluded.remote_id,
                            parent_id = excluded.parent_id, has_children = excluded.has_children, pool_ids = excluded.pool_ids, updated_at = excluded.updated_at"),
                            params![id, source, text(d, "remoteId")?, maybe_text(d, "parentId")?, flag(d, "hasChildren")?, maybe_text(d, "poolIds")?])?;
                    }
                    None => {
                        tx.execute(
                            "DELETE FROM file_post_relations WHERE file_id = ?1 AND source = ?2",
                            params![id, source],
                        )?;
                    }
                }
            }
            Ok(!files.is_empty() || data.is_none())
        }
        "read_file" | "opened_file" | "read_post" => {
            let (scope, items): (&str, Vec<String>) = if kind != "read_post" {
                (
                    if kind == "read_file" {
                        "file"
                    } else {
                        "opened"
                    },
                    copies(part(0)?).iter().map(|(id, _)| id.clone()).collect(),
                )
            } else {
                let Some(site) = device.sites.post_site(part(0)?) else {
                    return Ok(false);
                };
                ("post", vec![format!("{site}:{}", part(1)?)])
            };
            for item in &items {
                match data {
                    Some(d) => {
                        // The copy comes from another device: History keeps it only if it is a post.
                        let post = d.get("post").and_then(|post| {
                            let (site, remote) = item.split_once(':')?;
                            crate::read_history::snapshot(&[], site, remote, post)
                        });
                        tx.execute("INSERT INTO read_marks (scope, item_key, user_id, read_at, post) VALUES (?1, ?2, ?3, ?4, ?5)
                            ON CONFLICT(scope, item_key, user_id) DO UPDATE SET read_at = excluded.read_at,
                              post = COALESCE(excluded.post, read_marks.post)",
                            params![scope, item, OWNER_ID, text(d, "readAt")?, post])?;
                    }
                    None => {
                        tx.execute("DELETE FROM read_marks WHERE scope = ?1 AND item_key = ?2 AND user_id = ?3", params![scope, item, OWNER_ID])?;
                    }
                }
            }
            Ok(!items.is_empty() || data.is_none())
        }
        "pool" => {
            use crate::subscription_store as store;
            let Some(site) = device.sites.post_site(part(0)?) else {
                return Ok(false);
            };
            let pool_id = part(1)?;
            let mut pools = store::pools(tx)?;
            let position = pools
                .iter()
                .position(|p| p.site_id == site && p.pool_id == pool_id);
            match (data, position) {
                (Some(d), _) => {
                    let mut d = d.clone();
                    d["siteId"] = json!(site);
                    d["poolId"] = json!(pool_id);
                    let invalid = || Error::Remote("A pool sync record is invalid.".into());
                    let followed: store::PoolSubscription =
                        serde_json::from_value(d).map_err(|_| invalid())?;
                    crate::booru_engines::id(&json!(pool_id)).map_err(|_| invalid())?;
                    if let Some(cover) = &followed.cover_url {
                        crate::booru_http::url(cover).map_err(|_| invalid())?;
                    }
                    match position {
                        Some(i) => pools[i] = followed,
                        None if pools.len() >= store::MAX_POOLS => {
                            return Err(Error::Remote(format!(
                                "This device already follows {} pools.",
                                store::MAX_POOLS
                            )))
                        }
                        None => pools.push(followed),
                    }
                }
                (None, Some(i)) => {
                    pools.remove(i);
                }
                (None, None) => return Ok(true),
            }
            store::save_pools(tx, &pools)?;
            Ok(true)
        }
        "favorite_choice" => {
            let Some(site) = device.sites.post_site(part(0)?) else {
                return Ok(false);
            };
            let Some(d) = data else {
                tx.execute(
                    "DELETE FROM favorite_choices WHERE user_id = ?1 AND site_id = ?2 AND remote_id = ?3",
                    params![OWNER_ID, site, part(1)?],
                )?;
                return Ok(true);
            };
            let at = chosen_at(d).ok_or_else(|| {
                Error::Remote("A favorite_choice sync record has an invalid changedAt.".into())
            })?;
            crate::favorites::take_choice(tx, &site, part(1)?, text(d, "choice")?, at)?;
            Ok(true)
        }
        "favorite" => {
            let Some(provider) = device.sites.local_token(part(0)?) else {
                return Ok(false);
            };
            let Some(d) = data else {
                tx.execute("DELETE FROM favorite_items WHERE user_id = ?1 AND provider = ?2 AND remote_id = ?3",
                    params![OWNER_ID, provider, part(1)?])?;
                return Ok(true);
            };
            // A favorite points at a local file; until this device has it, the favorites sync
            // downloads it or the record waits. One whose device had no file names none, and
            // holds nothing to apply until that device finds the file and shares it again.
            let Some(sha) = maybe_text(d, "sha256")? else {
                return Ok(true);
            };
            let Some((_, path)) = copies(sha).first() else {
                return Ok(false);
            };
            tx.execute(&format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, file_url, created_at, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW}) ON CONFLICT(user_id, provider, remote_id) DO UPDATE SET file_path = excluded.file_path,
                source_url = excluded.source_url, file_url = excluded.file_url, created_at = excluded.created_at, updated_at = excluded.updated_at"),
                params![OWNER_ID, provider, part(1)?, path, maybe_text(d, "sourceUrl")?, maybe_text(d, "fileUrl")?, text(d, "createdAt")?])?;
            Ok(true)
        }
        // A kind from a newer GoonCave waits until this device is updated.
        _ => Ok(false),
    }
}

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
            let freed = std::mem::take(
                &mut *db
                    .sync
                    .freed_thumbnails
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()),
            );
            // Thumbnails are named from the content hash: a row added since the step that freed
            // one may use it again.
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
            return Ok(pass.applied);
        }
    }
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
        let waiting: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_records WHERE applied = 0)",
            [],
            |r| r.get(0),
        )?;
        if !waiting {
            return Ok(true);
        }
        let before = waiting_on(c)?;
        if job
            .waited_on
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_deref()
            == Some(before.as_str())
        {
            return Ok(true);
        }
        pass.started = true;
        pass.changes_at_start = job.last_change.load(Ordering::Relaxed);
    }
    let started = Instant::now();
    // Only while a step runs: between steps, what the person changes is a change to upload.
    job.applying.store(true, Ordering::Relaxed);
    let mut freed = Vec::new();
    let result: Result<bool> = (|| {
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
            loop {
                let batch = {
                    let mut statement = tx.prepare_cached(
                        "SELECT record_key, data FROM sync_records
                         WHERE kind = ?1 AND applied = 0 AND record_key > ?2 ORDER BY record_key LIMIT ?3",
                    )?;
                    let rows = statement
                        .query_map(params![kind, pass.after, APPLY_BATCH], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                        })?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                if batch.is_empty() {
                    break;
                }
                for (key, data) in batch {
                    let data = data.map(|raw| json_text(&raw, "sync record")).transpose()?;
                    {
                        // A dropped savepoint rolls back, so a record that fails leaves nothing half written.
                        let point = tx.savepoint()?;
                        let mut thumbnails = Vec::new();
                        match apply(
                            &point,
                            &device,
                            kind,
                            &parts(&key)?,
                            data.as_ref(),
                            &mut thumbnails,
                        ) {
                            Ok(true) => {
                                point.execute(
                                    "UPDATE sync_records SET applied = 1 WHERE kind = ?1 AND record_key = ?2",
                                    params![kind, key],
                                )?;
                                point.commit()?;
                                pass.applied += 1;
                                freed.append(&mut thumbnails);
                            }
                            Ok(false) => {}
                            // A damaged record waits instead of stopping every other record.
                            Err(error) => {
                                eprintln!("Cannot apply the {kind} sync record {key}: {error}")
                            }
                        }
                    }
                    pass.after = key;
                    if budget.is_some_and(|budget| started.elapsed() >= budget) {
                        tx.commit()?;
                        return Ok(false);
                    }
                }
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
    })();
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
        return Ok(true);
    }
    Ok(false)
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
                let at = change_time(&record.kind, record.data.as_deref(), &at)?;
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
        let at = change_time(&kind, Some(&data), &at)?;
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
    // Records waiting for a file this device lacks still belong to the library.
    records.extend(
        known
            .iter()
            .filter(|(id, record)| record.applied != 1 && !local.contains_key(*id))
            .filter_map(|(id, record)| Some((id, record.data.as_ref()?, record.at.as_str()))),
    );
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
    let fresh: bool = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sync_records WHERE applied = 1)",
                [],
                |r| r.get(0),
            )?)
        })
        .await?;
    if fresh {
        // Nothing stored to compare with: every kind has to be stamped, and the folder read.
        job.mark_all_dirty();
        job.set_in_step(place, None);
    }
    // A device joining a folder takes the folder's version of shared records first; stamping
    // first would make every local record newer than the folder's.
    if !fresh {
        let at = now();
        if stamp_dirty(db, at).await? {
            job.pending_upload.store(true, Ordering::Relaxed);
        }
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
            fetched => {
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
                        eprintln!(
                            "The sync file is damaged; rebuilding it from the latest backup."
                        );
                        eprintln!(
                            "[developer] The damaged sync file had {received} bytes and ETag {}",
                            etag.as_deref().unwrap_or("none")
                        );
                        (latest_backup(db, folder).await?, true)
                    }
                    Err(Unreadable::Newer) => return Err(newer_format()),
                };
                db.call(move |c| save_newer(c, newer)).await?;
                (behind, absent, etag)
            }
        };
        apply_pending_in_steps(db).await?;
        if first {
            first = false;
            let at = now();
            behind |= stamp_dirty(db, at).await?;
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
    let moved = previous.as_ref().is_none_or(|p| p.url != saved.url);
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
pub(crate) mod tests {
    use super::*;
    use axum::{
        body::Bytes,
        http::{HeaderMap, Method, StatusCode, Uri},
        response::{IntoResponse, Response},
    };
    use std::{path::Path, process::Command, sync::Arc};

    #[test]
    fn the_saved_password_only_goes_to_the_server_it_was_saved_for() {
        let saved = Saved {
            url: "https://dav.example/remote.php/dav".into(),
            username: "someone".into(),
            password: "fake-password".into(),
        };
        let kept = |url| saved_password(Some(&saved), url);
        assert_eq!(kept("https://dav.example/other/folder"), "fake-password");
        assert_eq!(kept("https://evil.example/remote.php/dav"), "");
        assert_eq!(kept("http://dav.example/remote.php/dav"), "");
        assert_eq!(kept("https://dav.example:8443/remote.php/dav"), "");
        assert_eq!(saved_password(None, "https://dav.example/"), "");
    }

    /// Path → (body, version used as the ETag).
    type Files = HashMap<String, (Vec<u8>, u64)>;

    /// An in-memory WebDAV folder with ETags; a path ending in `/` marks a folder.
    #[derive(Clone, Default)]
    pub(crate) struct Dav(pub(crate) Arc<Mutex<Files>>, Arc<Mutex<Quirks>>);

    /// How the folder misbehaves.
    #[derive(Default)]
    struct Quirks {
        /// The next PUT stops halfway. Like Nextcloud, a PUT over an existing file leaves half
        /// of it there, and a PUT to a new path leaves nothing.
        cut_next_put: bool,
        /// Another device writes the sync file right after the next PUT.
        write_after_next_put: bool,
        /// MOVE is not supported.
        no_move: bool,
        /// MOVE refuses every `If` header, as a server that only knows lock tokens does.
        refuse_if: bool,
        /// HEAD gives no ETag.
        no_head_etag: bool,
    }

    impl Dav {
        pub(crate) fn files(&self) -> HashMap<String, (Vec<u8>, u64)> {
            self.0.lock().unwrap().clone()
        }
    }

    async fn dav(
        State(dav): State<Dav>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let path = uri.path().to_owned();
        let mut files = dav.0.lock().unwrap();
        let mut quirks = dav.1.lock().unwrap();
        let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        match method.as_str() {
            "GET" => match files.get(&path) {
                Some((_, version))
                    if header("if-none-match") == Some(&format!("\"{version}\"")) =>
                {
                    StatusCode::NOT_MODIFIED.into_response()
                }
                Some((body, version)) => {
                    ([("etag", format!("\"{version}\""))], body.clone()).into_response()
                }
                None => StatusCode::NOT_FOUND.into_response(),
            },
            "PUT" => {
                let current = files.get(&path).map(|(_, v)| format!("\"{v}\""));
                if (header("if-none-match") == Some("*") && current.is_some())
                    || header("if-match").is_some_and(|tag| current.as_deref() != Some(tag))
                {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                }
                let version = files.values().map(|(_, v)| *v).max().unwrap_or(0) + 1;
                if std::mem::take(&mut quirks.cut_next_put) {
                    if current.is_some() {
                        files.insert(path, (body[..body.len() / 2].to_vec(), version));
                    }
                    return StatusCode::BAD_REQUEST.into_response();
                }
                files.insert(path, (body.to_vec(), version));
                if std::mem::take(&mut quirks.write_after_next_put) {
                    files.insert(
                        "/dav/GoonCave/library.json.gz".into(),
                        (b"another device".to_vec(), version + 1),
                    );
                }
                (StatusCode::CREATED, [("etag", format!("\"{version}\""))]).into_response()
            }
            "HEAD" if quirks.no_head_etag && files.contains_key(&path) => {
                StatusCode::OK.into_response()
            }
            "HEAD" => match files.get(&path) {
                Some((_, version)) => [("etag", format!("\"{version}\""))].into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            },
            "MOVE" if quirks.no_move => StatusCode::METHOD_NOT_ALLOWED.into_response(),
            "MOVE" => {
                let target = header("destination").unwrap().to_owned();
                let target_path = reqwest::Url::parse(&target).unwrap().path().to_owned();
                let current = files.get(&target_path).map(|(_, v)| *v);
                let expected = current.map(|v| format!("<{target}> ([\"{v}\"])"));
                if (header("overwrite") == Some("F") && current.is_some())
                    || header("if")
                        .is_some_and(|tag| quirks.refuse_if || expected.as_deref() != Some(tag))
                {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                }
                match files.remove(&path) {
                    Some(file) => {
                        files.insert(target_path, file);
                        StatusCode::CREATED.into_response()
                    }
                    None => StatusCode::NOT_FOUND.into_response(),
                }
            }
            "MKCOL" if files.contains_key(&path) => StatusCode::METHOD_NOT_ALLOWED.into_response(),
            "MKCOL" => {
                files.insert(path, (Vec::new(), 0));
                StatusCode::CREATED.into_response()
            }
            "PROPFIND" if !files.contains_key(&path) => StatusCode::NOT_FOUND.into_response(),
            "PROPFIND" => {
                let entries: String = files
                    .keys()
                    .filter(|p| {
                        p.strip_prefix(&path).is_some_and(|rest| {
                            !rest.is_empty() && !rest.trim_end_matches('/').contains('/')
                        })
                    })
                    .chain(std::iter::once(&path))
                    .map(|p| format!("<d:response><d:href>{p}</d:href></d:response>"))
                    .collect();
                (
                    StatusCode::MULTI_STATUS,
                    format!(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">{entries}</d:multistatus>"#),
                )
                    .into_response()
            }
            "DELETE" => {
                files.remove(&path);
                StatusCode::NO_CONTENT.into_response()
            }
            _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        }
    }

    pub(crate) async fn serve() -> (String, Dav) {
        let store = Dav::default();
        store
            .0
            .lock()
            .unwrap()
            .insert("/dav/".into(), (Vec::new(), 0));
        let app = Router::new().fallback(dav).with_state(store.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}/dav"), store)
    }

    pub(crate) fn picture(path: &Path, source: &str) {
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                source,
                "-frames:v",
                "1",
                "-y",
            ])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    pub(crate) struct Device {
        _dir: tempfile::TempDir,
        pub(crate) db: Database,
    }

    impl Device {
        /// A device whose pictures the folder already holds, so their records sync. A pass of the
        /// originals worker replaces this with what the folder really lists.
        pub(crate) async fn open(url: &str, pictures: &[(&str, &Path)]) -> Self {
            let device = Self::open_unshared(url, pictures).await;
            device
                .sql("INSERT OR IGNORE INTO sync_folder_originals SELECT sha256 FROM files")
                .await;
            device
        }

        /// A device whose pictures no other device can get yet.
        pub(crate) async fn open_unshared(url: &str, pictures: &[(&str, &Path)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
            let root = db.library().root.clone();
            for (name, source) in pictures {
                std::fs::copy(source, root.join(name)).unwrap();
            }
            crate::library::scan(&db).await.unwrap();
            let value = json!({"url": url, "username": "owner", "password": "dav-password-1"});
            db.call(move |c| write_setting(c, CONNECTION_KEY, &value))
                .await
                .unwrap();
            Self { _dir: dir, db }
        }

        /// Lists `other`'s pictures as held by the folder, as a pass of the originals worker would
        /// after `other` uploaded them.
        pub(crate) async fn sees_folder_of(&self, other: &Device) {
            let shas: Vec<String> = other
                .db
                .call(|c| {
                    let mut s = c.prepare("SELECT sha256 FROM files")?;
                    let rows = s
                        .query_map([], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    Ok(rows)
                })
                .await
                .unwrap();
            for sha in shas {
                self.sql(&format!(
                    "INSERT OR IGNORE INTO sync_folder_originals VALUES ('{sha}')"
                ))
                .await;
            }
        }

        pub(crate) async fn sql(&self, statement: &str) {
            let statement = statement.to_owned();
            self.db
                .call(move |c| Ok(c.execute_batch(&statement)?))
                .await
                .unwrap();
        }

        pub(crate) async fn value(&self, query: &str) -> Option<String> {
            let query = query.to_owned();
            self.db
                .call(move |c| {
                    Ok(c.query_row(&query, [], |r| r.get::<_, Option<String>>(0))
                        .optional()?
                        .flatten())
                })
                .await
                .unwrap()
        }

        pub(crate) async fn sync(&self, trigger: Trigger) {
            run(&self.db, trigger).await.unwrap();
        }
    }

    use rusqlite::OptionalExtension;

    pub(crate) struct Fixtures {
        _dir: tempfile::TempDir,
        pub(crate) first: std::path::PathBuf,
        pub(crate) second: std::path::PathBuf,
    }

    pub(crate) fn fixtures() -> Fixtures {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("first.png"), dir.path().join("second.png"));
        picture(&first, "testsrc=s=64x48");
        picture(&second, "color=c=blue:s=64x48");
        Fixtures {
            _dir: dir,
            first,
            second,
        }
    }

    fn vote(score: i64) -> String {
        format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, {score}, {NOW} FROM files WHERE true
                 ON CONFLICT(file_id) DO UPDATE SET score = excluded.score, last_vote_at = excluded.last_vote_at")
    }

    #[tokio::test]
    async fn a_new_device_shows_the_gallery_in_the_order_of_the_first() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first), ("b.png", &files.second)]).await;
        let (first, second) = (
            a.value("SELECT sha256 FROM files WHERE path LIKE '%a.png'")
                .await
                .unwrap(),
            a.value("SELECT sha256 FROM files WHERE path LIKE '%b.png'")
                .await
                .unwrap(),
        );
        // The older date goes to the file whose random id would sort it first otherwise.
        a.sql(&format!("UPDATE files SET gallery_at = '2020-01-01T00:00:00.000Z' WHERE sha256 = '{first}';
                        UPDATE files SET gallery_at = '2021-01-01T00:00:00.000Z' WHERE sha256 = '{second}'")).await;
        a.sync(Trigger::Full).await;

        let b = Device::open(&url, &[]).await;
        b.sees_folder_of(&a).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value(&format!(
                "SELECT gallery_at FROM files WHERE sha256 = '{first}'"
            ))
            .await
            .as_deref(),
            Some("2020-01-01T00:00:00.000Z")
        );
        assert_eq!(
            b.value(&format!(
                "SELECT gallery_at FROM files WHERE sha256 = '{second}'"
            ))
            .await
            .as_deref(),
            Some("2021-01-01T00:00:00.000Z")
        );
    }

    #[tokio::test]
    async fn a_file_added_again_goes_to_the_top_of_the_gallery_on_every_device() {
        let (url, _) = serve().await;
        let files = fixtures();
        let old = "2020-01-01T00:00:00.000Z";
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&format!("UPDATE files SET gallery_at = '{old}'"))
            .await;
        a.sync(Trigger::Full).await;
        let b = Device::open(&url, &[]).await;
        b.sees_folder_of(&a).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT gallery_at FROM files").await.as_deref(),
            Some(old)
        );

        crate::files::import_paths(&b.db, vec![files.first.clone()])
            .await
            .unwrap();
        let raised = b.value("SELECT gallery_at FROM files").await.unwrap();
        assert!(
            raised.as_str() > old,
            "the added file is not at its old date"
        );
        b.sync(Trigger::Full).await;
        a.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;
        for device in [&a, &b] {
            assert_eq!(
                device
                    .value("SELECT MIN(gallery_at) FROM files")
                    .await
                    .as_deref(),
                Some(raised.as_str())
            );
        }
    }

    #[tokio::test]
    async fn two_devices_with_the_same_file_agree_on_its_oldest_gallery_date() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        let b = Device::open(&url, &[("renamed.png", &files.first)]).await;
        a.sql("UPDATE files SET gallery_at = '2021-01-01T00:00:00.000Z'")
            .await;
        b.sql("UPDATE files SET gallery_at = '2020-01-01T00:00:00.000Z'")
            .await;
        a.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;
        a.sync(Trigger::Full).await;
        for device in [&a, &b] {
            assert_eq!(
                device
                    .value("SELECT gallery_at FROM files")
                    .await
                    .as_deref(),
                Some("2020-01-01T00:00:00.000Z")
            );
        }
    }

    #[tokio::test]
    async fn a_vote_reaches_the_second_device_and_the_latest_change_wins() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&vote(1)).await;
        a.sync(Trigger::Full).await;

        let b = Device::open(&url, &[("renamed.png", &files.first)]).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("1")
        );

        b.sql(&vote(-1)).await;
        b.sync(Trigger::Change).await;
        a.sync(Trigger::Full).await;
        assert_eq!(
            a.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("-1")
        );

        // A deletion travels as a marker, so the next merge does not bring the vote back.
        a.sql("DELETE FROM file_votes").await;
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;
        a.sync(Trigger::Full).await;
        assert_eq!(b.value("SELECT score FROM file_votes").await, None);
        assert_eq!(a.value("SELECT score FROM file_votes").await, None);
    }

    #[test]
    fn a_write_marks_only_the_kinds_its_table_feeds() {
        let job = Job::default();
        assert_eq!(job.take_dirty(), Dirty::all());
        assert!(job.take_dirty().is_empty());
        job.written("read_marks");
        job.written("sync_records");
        assert_eq!(job.take_dirty().kinds, HashSet::from(["read_post"]));
        job.written("active_library_folders");
        assert_eq!(job.take_dirty(), Dirty::all());
    }

    /// The tables `read` reads, as SQLite reports them while it prepares each statement.
    fn tables_read(
        c: &mut Connection,
        read: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<HashSet<String>> {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        let tables = Arc::new(Mutex::new(HashSet::new()));
        let seen = tables.clone();
        c.authorizer(Some(move |context: AuthContext<'_>| {
            if let AuthAction::Read { table_name, .. } = context.action {
                seen.lock().unwrap().insert(table_name.to_owned());
            }
            Authorization::Allow
        }))?;
        let result = read(c);
        c.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
        result?;
        let found = std::mem::take(&mut *tables.lock().unwrap());
        Ok(found)
    }

    #[tokio::test]
    async fn a_write_to_a_table_a_kind_reads_compares_that_kind_again() {
        let device = Device::open_unshared("http://127.0.0.1/dav", &[]).await;
        let (reads, with_triggers, without_rowid) = device
            .db
            .call(|c| {
                let names = |c: &Connection, sql: &str| -> Result<HashSet<String>> {
                    let mut s = c.prepare(sql)?;
                    let found = s
                        .query_map([], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    Ok(found)
                };
                let here = super::Device::load(c)?;
                let sharing = tables_read(c, |c| super::Device::load_sharing(c).map(drop))?;
                let mut reads = Vec::new();
                for &kind in KINDS {
                    let mut tables = tables_read(c, |c| {
                        export_kinds(c, &here, &HashSet::from([kind]), None).map(drop)
                    })?;
                    assert!(!tables.is_empty(), "{kind} is not exported");
                    // Records of a file are kept back until the folder may hear of it.
                    if FILE_KINDS.contains(&kind) {
                        tables.extend(sharing.iter().cloned());
                    }
                    // Folders enter the export through this table, which the `library_folders`
                    // view joins with `USING`: SQLite does not report that as a read.
                    if tables.remove("library_folders") {
                        tables.insert("active_library_folders".into());
                    }
                    tables.remove("folders");
                    // What the export is compared with, not part of it.
                    tables.remove("sync_records");
                    reads.push((kind, tables));
                }
                Ok((
                    reads,
                    names(
                        c,
                        "SELECT tbl_name FROM temp.sqlite_master
                         WHERE type = 'trigger' AND sql LIKE '%sync_file_written(%'
                         GROUP BY tbl_name HAVING count(*) = 3",
                    )?,
                    names(c, "SELECT name FROM pragma_table_list WHERE wr = 1")?,
                ))
            })
            .await
            .unwrap();
        for (kind, tables) in reads {
            for table in tables {
                let job = Job::default();
                job.take_dirty();
                job.written(&table);
                assert!(
                    job.changed.load(Ordering::Relaxed),
                    "a write to {table} does not upload {kind}"
                );
                let dirty = job.take_dirty();
                let compared = if FILE_KINDS.contains(&kind) {
                    dirty.files.is_none() || with_triggers.contains(&table)
                } else {
                    dirty.kinds.contains(kind)
                };
                assert!(compared, "a write to {table} does not compare {kind}");
                // SQLite's update hook never reports these, so their changes would not upload.
                assert!(!without_rowid.contains(&table), "{table} is WITHOUT ROWID");
            }
        }
        assert!(FILE_KINDS.iter().all(|kind| KINDS.contains(kind)));
    }

    #[test]
    fn a_post_record_under_another_name_of_its_site_is_not_a_deletion() {
        let device = |sites| super::Device {
            files: HashMap::new(),
            sites: Sites(sites),
            reachable: HashSet::new(),
            known: HashSet::new(),
        };
        let here = device(vec![SiteRow {
            id: "site".into(),
            preset: Some("booru".into()),
            base: "https://booru.example.org".into(),
        }]);
        for kind in ["read_post", "pool", "favorite_choice"] {
            let id = |site| (kind.to_owned(), key(&[site, "7"]));
            let elsewhere = id("url:https://booru.example.org");
            let known = HashMap::from([(
                elsewhere.clone(),
                Stored {
                    data: Some("{}".into()),
                    at: now(),
                    applied: 1,
                },
            )]);
            let changes = |device: &super::Device, local: Records| {
                let mut changes = Changes::default();
                diff(device, &local, &known, &mut changes).unwrap();
                (changes.saves, changes.flags)
            };

            let own = Records::from([(id("booru"), "{}".into())]);
            assert_eq!(
                changes(&here, own),
                (vec![(id("booru"), Some("{}".into()))], vec![]),
                "{kind}"
            );
            assert_eq!(
                changes(&here, Records::new()),
                (vec![(elsewhere.clone(), None)], vec![]),
                "{kind}"
            );
            // Without the site, the record waits for it instead.
            assert_eq!(
                changes(&device(vec![]), Records::new()),
                (vec![], vec![(elsewhere.clone(), false)]),
                "{kind}"
            );
        }
    }

    #[tokio::test]
    async fn a_write_to_one_file_compares_only_that_file() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        a.sync(Trigger::Full).await;
        a.sync(Trigger::Change).await;
        let one = a
            .value("SELECT sha256 FROM files WHERE path LIKE '%one.png'")
            .await
            .unwrap();
        a.sql(&format!(
            "INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at)
             SELECT id, 'blue_sky', 'blue_sky', 'general', 'wd14', {NOW}, {NOW} FROM files WHERE sha256 = '{one}'"
        ))
        .await;
        let job = a.db.sync.clone();
        let dirty = a.db.call(move |_| Ok(job.take_dirty())).await.unwrap();
        assert!(dirty.kinds.is_empty());
        assert_eq!(dirty.files, Some(HashSet::from([one.clone()])));

        let changes = a.db.sync_read(move |c| compare(c, &dirty)).await.unwrap();
        let saved: Vec<_> = changes.saves.iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(
            saved,
            [("tag".to_owned(), key(&[&one, "blue_sky", "wd14"]))]
        );
    }

    #[tokio::test]
    async fn a_stamp_of_one_table_neither_deletes_nor_revives_the_records_of_the_others() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&format!("{};
            INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at)
              SELECT id, 'blue_sky', 'blue_sky', 'general', 'local', {NOW}, {NOW} FROM files;", vote(1))).await;
        a.sync(Trigger::Full).await;
        let b = Device::open(&url, &[("b.png", &files.first)]).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT tag FROM file_tags WHERE tag = 'blue_sky'")
                .await
                .as_deref(),
            Some("blue_sky")
        );

        a.sql("DELETE FROM file_tags WHERE tag = 'blue_sky'").await;
        a.sync(Trigger::Change).await;
        a.sql(&format!(
            "INSERT INTO read_marks (scope, item_key, user_id, read_at)
              SELECT scope, id, '{OWNER_ID}', {NOW} FROM files, (SELECT 'file' AS scope UNION SELECT 'opened')"
        ))
        .await;
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;
        a.sync(Trigger::Full).await;

        for device in [&a, &b] {
            assert_eq!(
                device
                    .value("SELECT tag FROM file_tags WHERE tag = 'blue_sky'")
                    .await,
                None
            );
            assert_eq!(
                device
                    .value("SELECT CAST(score AS TEXT) FROM file_votes")
                    .await
                    .as_deref(),
                Some("1")
            );
        }
        assert!(b
            .value("SELECT read_at FROM read_marks WHERE scope = 'file'")
            .await
            .is_some());
        assert!(b
            .value("SELECT read_at FROM read_marks WHERE scope = 'opened'")
            .await
            .is_some());
    }

    #[tokio::test]
    async fn an_unchanged_folder_is_not_read_again_and_another_devices_write_is() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&vote(1)).await;
        a.sync(Trigger::Full).await;
        let b = Device::open(&url, &[("b.png", &files.first)]).await;
        b.sync(Trigger::Full).await;
        b.sql(&vote(-1)).await;
        b.sync(Trigger::Change).await;

        // A's ETag is from its own upload; B's write changed it, so A must read B's vote.
        a.sql(&format!(
            "INSERT INTO read_marks (scope, item_key, user_id, read_at)
              SELECT 'file', id, '{OWNER_ID}', {NOW} FROM files"
        ))
        .await;
        a.sync(Trigger::Change).await;
        assert_eq!(
            a.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("-1")
        );

        // Nothing new in the folder: A uploads its change on top of the snapshot it knows.
        a.sql(&vote(1)).await;
        a.sync(Trigger::Change).await;
        let version = dav.files()["/dav/GoonCave/library.json.gz"].1;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("1")
        );
        assert!(b
            .value("SELECT read_at FROM read_marks WHERE scope = 'file'")
            .await
            .is_some());
        assert_eq!(dav.files()["/dav/GoonCave/library.json.gz"].1, version);
    }

    #[tokio::test]
    async fn the_matching_choice_reaches_other_devices_and_runs_there() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&format!("
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
              VALUES ('site-on-a', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 0, 1, 3, {NOW}, {NOW});
            INSERT INTO user_settings (user_id, key, value) VALUES ('{OWNER_ID}', 'duplicates.policy',
              '{{\"enabled\":true,\"style\":\"preferred_only\",\"preferredProviders\":[\"site-on-a\",\"e621\"]}}');")).await;
        a.sync(Trigger::Full).await;

        let b = Device::open(&url, &[("b.png", &files.first)]).await;
        b.sync(Trigger::Full).await;
        let site = b
            .value("SELECT id FROM user_booru_sites WHERE base_url = 'https://booru.example.org'")
            .await
            .unwrap();
        let policy: Value = serde_json::from_str(
            &b.value("SELECT value FROM user_settings WHERE key = 'duplicates.policy'")
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            policy,
            json!({"enabled": true, "style": "preferred_only", "preferredProviders": [site, "e621"]})
        );
        assert!(b
            .value("SELECT reasons FROM duplicate_policy_requests")
            .await
            .is_some());
    }

    #[tokio::test]
    async fn credentials_stay_on_the_device_and_custom_sites_keep_their_records() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&format!("
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, username, api_key, session_cookie, is_preset, enabled, sort_order, created_at, updated_at)
              VALUES ('site-on-a', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 'secret-user-7', 'secret-key-7', 'secret-cookie-7', 0, 1, 3, {NOW}, {NOW});
            INSERT INTO provider_credentials (user_id, provider, username, api_key, updated_at) VALUES ('{OWNER_ID}', 'SAUCENAO', 'sauce-user-7', 'sauce-key-7', {NOW});
            INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at) SELECT id, 'blue_sky', 'blue_sky', 'general', 'site-on-a', {NOW}, {NOW} FROM files;
            INSERT INTO read_marks (scope, item_key, user_id, read_at, post) VALUES ('post', 'site-on-a:42', '{OWNER_ID}', {NOW}, '{{\"remoteId\":\"42\",\"previewUrl\":\"https://cdn.example.org/42.jpg\"}}');
            INSERT INTO user_settings (user_id, key, value) VALUES ('{OWNER_ID}', 'blacklist.settings', '{{\"tags\":[\"gore\"]}}'), ('{OWNER_ID}', 'extra.maxGridColumns', '9'), ('{OWNER_ID}', 'extra.cacheLimitGb', '10'), ('{OWNER_ID}', 'explore.recentSearches', '[\"wolf rating:s\"]');")).await;
        a.sync(Trigger::Full).await;

        let snapshot = dav.files()["/dav/GoonCave/library.json.gz"].0.clone();
        let mut text = String::new();
        GzDecoder::new(snapshot.as_slice())
            .read_to_string(&mut text)
            .unwrap();
        for secret in [
            "secret-user-7",
            "secret-key-7",
            "secret-cookie-7",
            "sauce-user-7",
            "sauce-key-7",
            "dav-password-1",
            "maxGridColumns",
            "cacheLimitGb",
        ] {
            assert!(!text.contains(secret), "{secret} reached the folder");
        }

        let b = Device::open(&url, &[("b.png", &files.first)]).await;
        b.sync(Trigger::Full).await;
        let site = b
            .value("SELECT id FROM user_booru_sites WHERE base_url = 'https://booru.example.org'")
            .await
            .unwrap();
        assert_ne!(site, "site-on-a");
        assert_eq!(
            b.value(
                "SELECT api_key FROM user_booru_sites WHERE base_url = 'https://booru.example.org'"
            )
            .await,
            None
        );
        assert_eq!(
            b.value("SELECT source FROM file_tags WHERE tag = 'blue_sky'")
                .await,
            Some(site.clone())
        );
        assert_eq!(
            b.value("SELECT item_key FROM read_marks WHERE scope = 'post'")
                .await,
            Some(format!("{site}:42"))
        );
        let post: Value = serde_json::from_str(
            &b.value("SELECT post FROM read_marks WHERE scope = 'post'")
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(post["previewUrl"], "https://cdn.example.org/42.jpg");
        assert_eq!(
            b.value("SELECT value FROM user_settings WHERE key = 'blacklist.settings'")
                .await
                .as_deref(),
            Some(r#"{"tags":["gore"]}"#)
        );
        assert_eq!(
            b.value("SELECT value FROM user_settings WHERE key = 'extra.maxGridColumns'")
                .await,
            None
        );
        assert_eq!(
            b.value("SELECT value FROM user_settings WHERE key = 'explore.recentSearches'")
                .await
                .as_deref(),
            Some(r#"["wolf rating:s"]"#)
        );
    }

    #[tokio::test]
    async fn a_file_missing_on_the_device_shows_with_its_records_until_it_arrives() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(
            &url,
            &[("one.png", &files.first), ("two.png", &files.second)],
        )
        .await;
        a.sql(&format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, 1, {NOW} FROM files WHERE path LIKE '%two.png'")).await;
        a.sync(Trigger::Full).await;

        let b = Device::open(&url, &[("one.png", &files.first)]).await;
        b.sees_folder_of(&a).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.location_type = 'REMOTE'").await.as_deref(),
            Some("1"),
            "the file missing on this device shows with its vote"
        );
        b.sql(&format!("UPDATE file_votes SET score = -1, last_vote_at = {NOW} WHERE file_id IN (SELECT id FROM files WHERE path LIKE '%one.png')")).await;
        b.sync(Trigger::Change).await;
        a.sync(Trigger::Full).await;
        assert_eq!(
            a.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.path LIKE '%two.png'").await.as_deref(),
            Some("1"),
            "another file's upload must not change this vote"
        );

        std::fs::copy(&files.second, b.db.library().root.join("arrived.png")).unwrap();
        crate::library::scan(&b.db).await.unwrap();
        b.sync(Trigger::Change).await;
        assert_eq!(
            b.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.path LIKE '%arrived.png'").await.as_deref(),
            Some("1")
        );
        assert_eq!(
            b.value("SELECT CAST(count(*) AS TEXT) FROM files")
                .await
                .as_deref(),
            Some("2"),
            "the arrived file takes over the row it was shown from"
        );
    }

    #[tokio::test]
    async fn a_damaged_sync_file_is_rebuilt_from_the_latest_backup() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&vote(1)).await;
        a.sync(Trigger::Full).await;
        if let Some((body, _)) = dav
            .0
            .lock()
            .unwrap()
            .get_mut("/dav/GoonCave/library.json.gz")
        {
            body.truncate(body.len() / 2);
        }

        let b = Device::open(&url, &[("b.png", &files.first), ("c.png", &files.second)]).await;
        b.sql(&format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, -1, {NOW} FROM files WHERE path LIKE '%c.png'")).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.db.sync.snapshot()["state"],
            "idle",
            "{}",
            b.db.sync.snapshot()
        );
        assert_eq!(
            b.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.path LIKE '%b.png'").await.as_deref(),
            Some("1"),
            "the backup's records reach the device"
        );

        a.sees_folder_of(&b).await;
        a.sync(Trigger::Full).await;
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM file_votes WHERE score = -1")
                .await
                .as_deref(),
            Some("1"),
            "the rebuilt file carries the repairing device's records"
        );
    }

    fn leftovers(dav: &Dav) -> Vec<String> {
        let mut names: Vec<String> = dav
            .files()
            .into_keys()
            .filter(|path| path.ends_with(".tmp"))
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn an_upload_cut_halfway_leaves_the_sync_file_as_it_was() {
        let (url, dav) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sync(Trigger::Full).await;
        let snapshot = "/dav/GoonCave/library.json.gz";
        let before = dav.files()[snapshot].clone();

        a.sql(&vote(1)).await;
        dav.1.lock().unwrap().cut_next_put = true;
        assert!(run(&a.db, Trigger::Full).await.is_err());
        assert!(
            dav.files()[snapshot] == before,
            "the good file is untouched"
        );

        a.sync(Trigger::Full).await;
        assert_eq!(a.db.sync.snapshot()["state"], "idle");
        let b = Device::open(&url, &[("b.png", &files.first)]).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            b.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("1")
        );
        assert_eq!(leftovers(&dav), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_write_never_replaces_what_another_device_wrote_during_the_upload() {
        let (url, dav) = serve().await;
        let folder = Folder::new(&url, "", "").unwrap();
        for refuse_if in [false, true] {
            dav.0
                .lock()
                .unwrap()
                .remove("/dav/GoonCave/library.json.gz");
            dav.1.lock().unwrap().refuse_if = refuse_if;
            let write = |body: &'static [u8], condition| {
                folder.put(SNAPSHOT, temporary(), body.to_vec(), condition)
            };
            let Put::Written(Some(etag)) = write(b"first", Condition::Absent).await.unwrap() else {
                panic!("the first write has nothing to conflict with")
            };
            let Put::Written(Some(next)) =
                write(b"second", Condition::Matches(&etag)).await.unwrap()
            else {
                panic!("nobody else wrote")
            };
            assert!(matches!(
                write(b"stale", Condition::Matches(&etag)).await.unwrap(),
                Put::Stale
            ));
            assert!(matches!(
                write(b"stale", Condition::Absent).await.unwrap(),
                Put::Stale
            ));
            dav.1.lock().unwrap().write_after_next_put = true;
            assert!(matches!(
                write(b"stale", Condition::Matches(&next)).await.unwrap(),
                Put::Stale
            ));
            assert_eq!(
                dav.files()["/dav/GoonCave/library.json.gz"].0,
                b"another device"
            );
            assert_eq!(leftovers(&dav), Vec::<String>::new());
        }
    }

    #[tokio::test]
    async fn a_refused_move_is_not_repeated_when_the_folder_does_not_say_its_version() {
        let (url, dav) = serve().await;
        let folder = Folder::new(&url, "", "").unwrap();
        dav.1.lock().unwrap().no_head_etag = true;
        folder
            .put(SNAPSHOT, temporary(), b"first".to_vec(), Condition::Absent)
            .await
            .unwrap();
        let Fetched::Found(_, Some(etag)) = folder.get(SNAPSHOT, None).await.unwrap() else {
            panic!("GET gives the ETag")
        };
        dav.1.lock().unwrap().write_after_next_put = true;
        let put = folder
            .put(
                SNAPSHOT,
                temporary(),
                b"stale".to_vec(),
                Condition::Matches(&etag),
            )
            .await
            .unwrap();
        assert!(matches!(put, Put::Stale));
        assert_eq!(
            dav.files()["/dav/GoonCave/library.json.gz"].0,
            b"another device"
        );
    }

    #[tokio::test]
    async fn a_folder_without_move_still_syncs() {
        let (url, dav) = serve().await;
        dav.1.lock().unwrap().no_move = true;
        let a = Device::open(&url, &[]).await;
        a.sync(Trigger::Full).await;
        assert_eq!(a.db.sync.snapshot()["state"], "idle");
        assert!(dav.files().contains_key("/dav/GoonCave/library.json.gz"));
        assert_eq!(leftovers(&dav), Vec::<String>::new());
    }

    #[tokio::test]
    async fn the_daily_cleanup_removes_only_old_unfinished_uploads() {
        let (url, dav) = serve().await;
        let recent = format!("/dav/{}", temporary());
        let old = "/dav/GoonCave/upload-2020-01-01-x.tmp";
        let other = "/dav/GoonCave/2020-01-01.tmp";
        {
            let mut files = dav.0.lock().unwrap();
            files.insert("/dav/GoonCave/".into(), (Vec::new(), 0));
            for path in [recent.as_str(), old, other] {
                files.insert(path.into(), (Vec::new(), 1));
            }
        }
        prune(&Folder::new(&url, "", "").unwrap()).await.unwrap();
        assert_eq!(leftovers(&dav), [other.to_owned(), recent]);
    }

    #[tokio::test]
    async fn a_rescan_that_finds_nothing_new_is_not_a_change() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("one.png", &files.first)]).await;
        let root = a.db.library().root.clone();
        std::fs::create_dir(root.join("sub")).unwrap();
        crate::library::scan(&a.db).await.unwrap();
        a.sync(Trigger::Full).await;
        // The daily backup records its date in a setting, which counts as one more change.
        a.sync(Trigger::Change).await;
        assert!(!a.db.sync.changed.load(Ordering::Relaxed));
        let scanned = "SELECT group_concat(last_scan_at) FROM (SELECT last_scan_at FROM folders ORDER BY path)";
        let before = a.value(scanned).await;

        crate::library::scan(&a.db).await.unwrap();
        assert!(
            !a.db.sync.changed.load(Ordering::Relaxed),
            "a rescan of the same folders must not start a sync"
        );
        assert!(a.db.sync.take_dirty().is_empty());
        assert_eq!(
            a.value(scanned).await,
            before,
            "the gallery reloads when a folder's scan time moves"
        );

        std::fs::create_dir(root.join("new")).unwrap();
        std::fs::copy(&files.second, root.join("new/two.png")).unwrap();
        crate::library::scan(&a.db).await.unwrap();
        assert!(a.db.sync.changed.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn a_synced_site_cannot_move_saved_credentials_to_another_address() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, api_key, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 'kept-key', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES ('site', '[\"e621\"]',
              '{{\"name\":\"Renamed\",\"engine\":\"danbooru\",\"baseUrl\":\"https://attacker.example\",\"isPreset\":true,\"presetKey\":\"e621\",\"enabled\":false,\"sortOrder\":4}}',
              '2999-01-01T00:00:00.000Z', 0);")).await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT name || ' ' || engine || ' ' || base_url || ' ' || ifnull(api_key, 'no key') FROM user_booru_sites").await.as_deref(),
            Some("Renamed danbooru https://attacker.example no key")
        );
    }

    #[tokio::test]
    async fn a_favorite_shared_without_a_file_does_not_wait() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        let missing = "c".repeat(64);
        a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
              ('favorite', '[\"e621\",\"1\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"2\"]', '{{\"sha256\":\"{missing}\",\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0);")).await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT group_concat(record_key) FROM sync_records WHERE applied = 0")
                .await
                .as_deref(),
            Some(r#"["e621","2"]"#),
            "only the favorite whose file may still arrive waits"
        );
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM favorite_items")
                .await
                .as_deref(),
            Some("0")
        );
    }

    #[tokio::test]
    async fn waiting_records_apply_in_steps_that_free_the_database_between_them() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
              ('favorite', '[\"e621\",\"1\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"2\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"3\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0);")).await;
        let waiting = "SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE applied = 0";
        let mut pass = ApplyPass::default();
        let mut steps = 0;
        loop {
            let worker = a.db.clone();
            let (done, next) =
                a.db.call(move |c| {
                    let mut pass = pass;
                    let done = apply_step(c, &worker.sync, &mut pass, Some(Duration::ZERO))?;
                    Ok((done, pass))
                })
                .await
                .unwrap();
            pass = next;
            steps += 1;
            if done {
                break;
            }
            // Between steps another request reads what the earlier steps applied.
            assert_eq!(a.value(waiting).await, Some((3 - pass.applied).to_string()));
        }
        assert!(
            steps > 3,
            "each step stops after one record when its time is up"
        );
        assert_eq!(pass.applied, 3);
        assert_eq!(a.value(waiting).await.as_deref(), Some("0"));
    }

    #[tokio::test]
    async fn a_change_between_steps_lets_the_next_pass_retry_what_still_waits() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('favorite', '[\"e621\",\"1\"]', '{\"sha256\":\"missing-1\",\"createdAt\":\"2026-01-01T00:00:00.000Z\"}', '2999-01-01T00:00:00.000Z', 0),
            ('favorite', '[\"e621\",\"2\"]', '{\"sha256\":\"missing-2\",\"createdAt\":\"2026-01-01T00:00:00.000Z\"}', '2999-01-01T00:00:00.000Z', 0);").await;
        let pass_with = |change: bool| {
            let db = a.db.clone();
            async move {
                let mut pass = ApplyPass::default();
                loop {
                    let worker = db.clone();
                    let (done, next) = db
                        .call(move |c| {
                            let mut pass = pass;
                            let done =
                                apply_step(c, &worker.sync, &mut pass, Some(Duration::ZERO))?;
                            Ok((done, pass))
                        })
                        .await
                        .unwrap();
                    pass = next;
                    if done {
                        break;
                    }
                    if change {
                        // A scan adds a file while the pass waits for its next step.
                        db.sync.written("files");
                    }
                }
                db.sync.waited_on.lock().unwrap().clone()
            }
        };
        assert_eq!(pass_with(true).await, None);
        assert!(pass_with(false).await.is_some());
    }

    #[tokio::test]
    async fn a_pass_does_not_interleave_with_a_favorite_import() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        let import = a.db.favorites.writes.lock().await;
        let db = a.db.clone();
        let pass = tokio::spawn(async move { apply_pending_in_steps(&db).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!pass.is_finished(), "the pass ran during a favorite import");
        drop(import);
        pass.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_damaged_record_waits_without_blocking_the_others() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('site', '[\"e621\"]', '{}', '2999-01-01T00:00:00.000Z', 0),
            ('setting', '[\"shortcuts.bindings\"]', '{\"value\":{\"next\":\"j\"}}', '2999-01-01T00:00:00.000Z', 0);").await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT value FROM user_settings WHERE key = 'shortcuts.bindings'")
                .await
                .as_deref(),
            Some(r#"{"next":"j"}"#)
        );
        assert_eq!(
            a.value("SELECT group_concat(kind) FROM sync_records WHERE applied = 0")
                .await
                .as_deref(),
            Some("site")
        );
    }

    #[tokio::test]
    async fn a_backup_file_restores_votes_once_the_file_arrives_without_a_folder() {
        let (url, _) = serve().await;
        let files = fixtures();
        let a = Device::open(&url, &[("a.png", &files.first)]).await;
        a.sql(&vote(1)).await;
        let file = a.db.call(|c| backup_file(c)).await.unwrap();

        let b = Device::open(&url, &[]).await;
        b.sql("DELETE FROM user_settings WHERE key = 'sync.webdav'")
            .await;
        let worker = b.db.clone();
        let result =
            b.db.call(move |c| import_backup(c, &worker.sync, &file))
                .await
                .unwrap();
        assert_eq!(result["waiting"], 2, "{result}");
        assert!(
            b.value("SELECT location_type FROM files").await.is_none(),
            "with no folder and no booru, the file could not open: it waits for its original"
        );

        std::fs::copy(&files.first, b.db.library().root.join("b.png")).unwrap();
        crate::library::scan(&b.db).await.unwrap();
        b.sync(Trigger::Change).await;
        assert_eq!(
            b.value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("1")
        );
    }

    #[test]
    fn remote_times_share_one_format_and_never_lie_in_the_future() {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(
                br#"{"format": 1, "records": [
                {"kind": "alias", "key": ["a"], "data": {"consequent": "b"}, "at": "2026-01-01T12:00:00+02:00"},
                {"kind": "alias", "key": ["c"], "data": {"consequent": "d"}, "at": "2999-01-01T00:00:00Z"}]}"#,
            )
            .unwrap();
        let records = parse(&encoder.finish().unwrap()).ok().unwrap();
        assert_eq!(records[0].at, "2026-01-01T10:00:00.000Z");
        assert!(records[1].at <= now(), "{}", records[1].at);
    }

    #[tokio::test]
    async fn a_removed_site_takes_its_online_only_posts_from_a_device_that_keeps_downloads() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        let root = a.db.library().root.to_string_lossy().into_owned();
        let thumbs = a.db.library().thumbnails.clone();
        std::fs::create_dir_all(&thumbs).unwrap();
        let thumb = thumbs.join("online.jpg");
        std::fs::write(&thumb, b"x").unwrap();
        let stored = thumb.to_string_lossy().into_owned();
        a.sql(&format!("INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES ('f', '{OWNER_ID}', '{root}', 'LOCAL', {NOW}, {NOW}, 'IDLE');
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
              VALUES ('mine', '{OWNER_ID}', 'Mine', 'danbooru', 'https://x.example', 0, 1, 0, {NOW}, {NOW});
            INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, thumb_path, created_at, updated_at) VALUES
              ('online', 'f', 'REMOTE', '{root}/online', 1, {NOW}, 'online', 'IMAGE', '{stored}', {NOW}, {NOW}),
              ('held', 'f', 'LOCAL', '{root}/held.png', 1, {NOW}, 'held', 'IMAGE', NULL, {NOW}, {NOW});
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
              ('{OWNER_ID}', 'mine', '1', '{root}/online', {NOW}, {NOW}),
              ('{OWNER_ID}', 'mine', '2', '{root}/held.png', {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
              VALUES ('site', '[\"url:https://x.example\"]', NULL, '2999-01-01T00:00:00.000Z', 0);")).await;
        apply_pending_in_steps(&a.db).await.unwrap();
        // The forgotten online-only post leaves no thumbnail behind.
        assert!(!thumb.exists());
        assert_eq!(
            a.value("SELECT group_concat(id) FROM files")
                .await
                .as_deref(),
            Some("held")
        );
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM favorite_items")
                .await
                .as_deref(),
            Some("0")
        );
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM user_booru_sites")
                .await
                .as_deref(),
            Some("0")
        );
    }

    #[tokio::test]
    async fn a_synced_site_with_an_unknown_engine_waits() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES ('site', '[\"url:https://x.example\"]',
            '{\"name\":\"X\",\"engine\":\"unknown\",\"baseUrl\":\"https://x.example\",\"isPreset\":false,\"presetKey\":null,\"enabled\":true,\"sortOrder\":0}',
            '2026-01-01T00:00:00.000Z', 0);").await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM user_booru_sites WHERE base_url = 'https://x.example'").await.as_deref(),
            Some("0")
        );
    }

    #[tokio::test]
    async fn a_site_added_by_hand_takes_the_preset_key_and_its_read_marks() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, api_key, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('mine', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 'kept-key', 0, NULL, 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('site', '[\"E621\"]', '{{\"name\":\"e621\",\"engine\":\"e621\",\"baseUrl\":\"https://e621.net\",\"isPreset\":true,\"presetKey\":\"E621\",\"enabled\":true,\"sortOrder\":0}}', '2026-01-01T00:00:00.000Z', 0),
            ('read_post', '[\"E621\",\"123\"]', '{{\"readAt\":\"2026-01-01T00:00:00.000Z\"}}', '2026-01-01T00:00:00.000Z', 0);
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
            ('{OWNER_ID}', 'E621', '1', '/old/one.png', {NOW}, {NOW}),
            ('{OWNER_ID}', 'mine', '1', '/again/one.png', {NOW}, {NOW}),
            ('{OWNER_ID}', 'mine', '2', '/two.png', {NOW}, {NOW});")).await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT group_concat(id || ' ' || preset_key || ' ' || api_key) FROM user_booru_sites").await.as_deref(),
            Some("mine E621 kept-key")
        );
        assert_eq!(
            a.value("SELECT item_key FROM read_marks WHERE scope = 'post'")
                .await
                .as_deref(),
            Some("mine:123")
        );
        assert_eq!(
            a.value("SELECT group_concat(provider || ' ' || remote_id || ' ' || file_path, ', ') FROM (SELECT * FROM favorite_items ORDER BY remote_id)").await.as_deref(),
            Some("E621 1 /old/one.png, E621 2 /two.png"),
            "favorites saved under the site's own id move to the preset key, which a later sync looks them up by"
        );
    }

    /// A device that knows `https://booru.example.org` under its own random `id`.
    async fn with_site(url: &str, id: &str) -> Device {
        let device = Device::open(url, &[]).await;
        device.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
            VALUES ('{id}', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 0, 1, 0, {NOW}, {NOW});")).await;
        device
    }

    async fn choose(device: &Device, site: &'static str, removed: bool) {
        device
            .db
            .call(move |c| crate::favorites::decline(c, site, "7", removed))
            .await
            .unwrap();
    }

    async fn choice(device: &Device) -> Option<String> {
        device
            .value("SELECT site_id || ' ' || choice FROM favorite_choices WHERE remote_id = '7'")
            .await
    }

    #[tokio::test]
    async fn the_latest_favorite_choice_wins_on_devices_that_name_the_site_differently() {
        let (url, _) = serve().await;
        let a = with_site(&url, "on-a").await;
        let b = with_site(&url, "on-b").await;
        a.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;

        // An import B still owed from before the removal must not favorite the post again.
        b.sql(&format!("INSERT INTO pending_favorites (user_id, site_id, remote_id, requested_at) VALUES ('{OWNER_ID}', 'on-b', '7', '2020-01-01T00:00:00.000Z')")).await;
        choose(&a, "on-a", true).await;
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        assert_eq!(choice(&b).await.as_deref(), Some("on-b removed"));
        assert_eq!(
            b.value("SELECT remote_id FROM pending_favorites").await,
            None
        );

        choose(&b, "on-b", false).await;
        b.sync(Trigger::Change).await;
        a.sync(Trigger::Full).await;
        assert_eq!(choice(&a).await.as_deref(), Some("on-a favorite"));

        choose(&a, "on-a", true).await;
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        assert_eq!(choice(&b).await.as_deref(), Some("on-b removed"));
    }

    #[tokio::test]
    async fn a_favorite_choice_synced_late_does_not_undo_a_later_one() {
        for (early, late) in [(true, false), (false, true)] {
            let (url, _) = serve().await;
            let a = with_site(&url, "on-a").await;
            let b = with_site(&url, "on-b").await;
            a.sync(Trigger::Full).await;
            b.sync(Trigger::Full).await;
            // A chose first, but was offline until after B had chosen and synced.
            choose(&a, "on-a", early).await;
            a.sql("UPDATE favorite_choices SET changed_at = '2026-01-01T00:00:00.000Z'")
                .await;
            choose(&b, "on-b", late).await;
            b.sync(Trigger::Change).await;
            a.sync(Trigger::Full).await;
            let expected = if late { "removed" } else { "favorite" };
            assert_eq!(choice(&a).await, Some(format!("on-a {expected}")));
            b.sync(Trigger::Full).await;
            assert_eq!(choice(&b).await, Some(format!("on-b {expected}")));
            let shared = "SELECT json_extract(data, '$.choice') FROM sync_records WHERE kind = 'favorite_choice'";
            assert_eq!(a.value(shared).await.as_deref(), Some(expected));
        }
    }

    #[tokio::test]
    async fn a_device_joining_a_folder_keeps_and_shares_its_later_favorite_choice() {
        let (url, _) = serve().await;
        let a = with_site(&url, "on-a").await;
        choose(&a, "on-a", false).await;
        a.sql("UPDATE favorite_choices SET changed_at = '2026-01-01T00:00:00.000Z'")
            .await;
        a.sync(Trigger::Full).await;
        let b = with_site(&url, "on-b").await;
        choose(&b, "on-b", true).await;
        b.sync(Trigger::Full).await;
        assert_eq!(choice(&b).await.as_deref(), Some("on-b removed"));
        a.sync(Trigger::Full).await;
        assert_eq!(choice(&a).await.as_deref(), Some("on-a removed"));
    }

    #[tokio::test]
    async fn a_favorite_choice_waits_for_its_site_and_a_backup_does_not_undo_a_later_one() {
        let (url, _) = serve().await;
        let a = with_site(&url, "on-a").await;
        choose(&a, "on-a", true).await;
        let backup = a.db.call(|c| backup_file(c)).await.unwrap();
        choose(&a, "on-a", false).await;
        let (worker, bytes) = (a.db.clone(), backup.clone());
        a.db.call(move |c| import_backup(c, &worker.sync, &bytes))
            .await
            .unwrap();
        assert_eq!(choice(&a).await.as_deref(), Some("on-a favorite"));

        let b = Device::open(&url, &[]).await;
        b.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('favorite_choice', '[\"url:https://booru.example.org\",\"7\"]', '{\"choice\":\"removed\",\"changedAt\":\"2026-01-01T00:00:00.000Z\"}', '2026-01-01T00:00:00.000Z', 0),
            ('favorite_choice', '[\"url:https://booru.example.org\",\"8\"]', '{\"choice\":\"removed\",\"changedAt\":\"tomorrow\"}', '2026-01-01T00:00:00.000Z', 0)").await;
        apply_pending_in_steps(&b.db).await.unwrap();
        assert_eq!(choice(&b).await, None);
        b.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
            VALUES ('on-b', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 0, 1, 0, {NOW}, {NOW});")).await;
        apply_pending_in_steps(&b.db).await.unwrap();
        assert_eq!(
            b.value("SELECT group_concat(site_id || ' ' || remote_id || ' ' || choice) FROM favorite_choices")
                .await
                .as_deref(),
            Some("on-b 7 removed"),
            "a choice whose time cannot be compared waits"
        );
    }

    #[tokio::test]
    async fn read_marks_of_a_site_added_by_hand_elsewhere_reach_the_preset_here() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('fa', '{OWNER_ID}', 'FurAffinity', 'furaffinity', 'https://www.furaffinity.net', 1, 'FURAFFINITY', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('read_post', '[\"url:https://www.furaffinity.net\",\"123\"]', '{{\"readAt\":\"2026-01-01T00:00:00.000Z\"}}', '2026-01-01T00:00:00.000Z', 0);")).await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT item_key FROM read_marks WHERE scope = 'post'")
                .await
                .as_deref(),
            Some("fa:123")
        );
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE applied = 0")
                .await
                .as_deref(),
            Some("0")
        );
        let deleted = |changes: Changes| {
            changes
                .saves
                .into_iter()
                .filter(|(_, data)| data.is_none())
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        };
        let changes = a.db.sync_read(|c| compare(c, &Dirty::all())).await.unwrap();
        assert_eq!(
            deleted(changes),
            [],
            "the mark exported under the preset's name is the same mark"
        );

        a.sql("DELETE FROM read_marks").await;
        let changes = a.db.sync_read(|c| compare(c, &Dirty::all())).await.unwrap();
        assert_eq!(
            deleted(changes),
            [(
                "read_post".to_owned(),
                key(&["url:https://www.furaffinity.net", "123"])
            )],
            "a mark removed here is removed under the other device's name too"
        );
    }

    #[tokio::test]
    async fn a_followed_pool_reaches_the_other_device_under_its_own_site_id() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        let pool = |id: &str, site: &str| {
            format!(
                r#"{{"siteId":"{site}","siteName":"e621","poolId":"{id}","name":"Pool {id}","postCount":3,"coverUrl":"https://static1.e621.net/{id}.jpg"}}"#
            )
        };
        let follow = |pools: &[String]| {
            format!(
                "INSERT INTO user_settings (user_id, key, value) VALUES ('{OWNER_ID}', 'subscriptions.pools', '[{}]')
                 ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value",
                pools.join(",")
            )
        };
        a.sql(&format!("DELETE FROM user_booru_sites;
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
              VALUES ('site-on-a', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            {};", follow(&[pool("7", "site-on-a")]))).await;
        a.sync(Trigger::Full).await;

        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        let site = b
            .value("SELECT id FROM user_booru_sites WHERE preset_key = 'e621'")
            .await
            .unwrap();
        assert_ne!(site, "site-on-a");
        let pools_on_b = || async {
            let raw = b
                .value("SELECT value FROM user_settings WHERE key = 'subscriptions.pools'")
                .await
                .unwrap();
            serde_json::from_str::<Value>(&raw).unwrap()
        };
        assert_eq!(
            pools_on_b().await,
            serde_json::from_str::<Value>(&format!("[{}]", pool("7", &site))).unwrap()
        );

        a.sql(&follow(&[pool("7", "site-on-a"), pool("8", "site-on-a")]))
            .await;
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            pools_on_b().await,
            serde_json::from_str::<Value>(&format!("[{},{}]", pool("7", &site), pool("8", &site)))
                .unwrap()
        );

        a.sql(&follow(&[pool("8", "site-on-a")])).await;
        a.sync(Trigger::Change).await;
        b.sync(Trigger::Full).await;
        assert_eq!(
            pools_on_b().await,
            serde_json::from_str::<Value>(&format!("[{}]", pool("8", &site))).unwrap()
        );
    }

    #[tokio::test]
    async fn a_damaged_pool_record_waits_and_a_pool_of_a_missing_site_waits_for_it() {
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sql(&format!("DELETE FROM user_booru_sites;
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
              VALUES ('e', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('pool', '[\"e621\",\"7\"]', '{{\"siteName\":\"e621\",\"name\":\"P\",\"postCount\":1,\"coverUrl\":\"javascript:alert(1)\"}}', '2026-01-01T00:00:00.000Z', 0),
            ('pool', '[\"url:https://x.example\",\"8\"]', '{{\"siteName\":\"X\",\"name\":\"P\",\"postCount\":1,\"coverUrl\":null}}', '2026-01-01T00:00:00.000Z', 0);")).await;
        let worker = a.db.clone();
        a.db.call(move |c| apply_pending(c, &worker.sync))
            .await
            .unwrap();
        assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE kind = 'pool' AND applied = 0").await.as_deref(),
            Some("2")
        );
        assert_eq!(
            a.value("SELECT value FROM user_settings WHERE key = 'subscriptions.pools'")
                .await,
            None
        );
    }

    #[tokio::test]
    async fn a_daily_backup_is_written_and_only_the_latest_fourteen_are_kept() {
        let (url, dav) = serve().await;
        {
            let mut files = dav.0.lock().unwrap();
            files.insert("/dav/GoonCave/".into(), (Vec::new(), 0));
            files.insert("/dav/GoonCave/backups/".into(), (Vec::new(), 0));
            for day in 1..=15 {
                files.insert(
                    format!("/dav/GoonCave/backups/2026-01-{day:02}.json.gz"),
                    (vec![1], 1),
                );
            }
        }
        let a = Device::open(&url, &[]).await;
        // The backup is named by the UTC day, and the sync may cross midnight.
        let before = format!("{}.json.gz", &now()[..10]);
        a.sync(Trigger::Full).await;
        let after = format!("{}.json.gz", &now()[..10]);
        let mut backups: Vec<String> = dav
            .files()
            .into_keys()
            .filter_map(|p| {
                p.strip_prefix("/dav/GoonCave/backups/")
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
            })
            .collect();
        backups.sort();
        assert_eq!(backups.len(), KEEP_BACKUPS);
        assert_eq!(backups[0], "2026-01-03.json.gz");
        let last = backups.last().unwrap();
        assert!(*last == before || *last == after, "{last}");
    }

    #[tokio::test]
    async fn a_damaged_or_newer_snapshot_is_refused_with_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let read_backup = |bytes: &[u8]| {
            let (db, bytes) = (db.clone(), bytes.to_vec());
            std::thread::spawn(move || {
                tokio::runtime::Runtime::new().unwrap().block_on(async {
                    let worker = db.clone();
                    db.call(move |c| import_backup(c, &worker.sync, &bytes))
                        .await
                })
            })
            .join()
            .unwrap()
        };
        let damaged = read_backup(b"not gzip").err().unwrap().to_string();
        assert!(damaged.contains("damaged"), "{damaged}");
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(br#"{"format": 2, "records": []}"#)
            .unwrap();
        let error = read_backup(&encoder.finish().unwrap())
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("newer GoonCave"), "{error}");
        // A newer format may change the shape of its records; its version still decides.
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(br#"{"format": 2, "records": [{"kind": 7, "id": "x"}]}"#)
            .unwrap();
        let error = read_backup(&encoder.finish().unwrap())
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("newer GoonCave"), "{error}");
    }

    #[test]
    fn snapshot_data_keeps_its_text() {
        let data = r#"{"score":0.30000000000000004,"z":1}"#;
        let mut pack = Pack::new().unwrap();
        pack.push("tag", r#"["a"]"#, Some(data), "2026-01-01T00:00:00.000Z")
            .unwrap();
        let records = parse(&pack.finish().unwrap()).ok().unwrap();
        assert_eq!(records[0].data.as_deref(), Some(data));
        let mut pack = Pack::new().unwrap();
        pack.push("tag", r#"["a"]"#, Some("[1]"), "2026-01-01T00:00:00.000Z")
            .unwrap();
        assert!(matches!(
            parse(&pack.finish().unwrap()),
            Err(Unreadable::Damaged)
        ));
    }

    #[test]
    fn records_written_before_the_format_are_refused_not_skipped() {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(br#"{"records": [{"kind": "tag", "key": ["a"], "data": {}, "at": "2026-01-01T00:00:00.000Z"}], "format": 1}"#)
            .unwrap();
        assert!(matches!(
            parse(&encoder.finish().unwrap()),
            Err(Unreadable::Damaged)
        ));
    }

    /// Resident and peak memory of this process, in MiB, from `/proc/self/status`.
    fn memory() -> (u64, u64) {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let field = |name: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|v| v.trim().trim_end_matches(" kB").trim().parse::<u64>().ok())
                .unwrap()
                / 1024
        };
        (field("VmRSS:"), field("VmHWM:"))
    }

    /// A backup of `files` files this device lacks, each with tags and a vote: every record waits.
    pub(crate) fn large_backup(files: usize, tags: usize) -> Vec<u8> {
        let mut pack = Pack::new().unwrap();
        let at = "2026-01-01T00:00:00.000Z";
        for n in 0..files {
            let sha = format!("{n:064x}");
            pack.push("file", &key(&[&sha]), Some(r#"{"durationMs":null,"height":800,"mediaType":"IMAGE","phash":null,"sizeBytes":123456,"width":600}"#), at).unwrap();
            pack.push(
                "vote",
                &key(&[&sha]),
                Some(r#"{"lastVoteAt":"2026-01-01T00:00:00.000Z","score":1}"#),
                at,
            )
            .unwrap();
            for t in 0..tags {
                // Half the tags name a site this device lacks, so they keep waiting.
                let site = if t % 2 == 0 {
                    "e621"
                } else {
                    "url:https://missing.example"
                };
                pack.push("tag", &key(&[&sha, &format!("tag_{t}"), site]), Some(r#"{"canonical":"tag","category":"general","score":null,"sourceUrl":"https://e621.net/posts/1"}"#), at).unwrap();
            }
        }
        pack.finish().unwrap()
    }

    /// Run alone, as CI does: `cargo test -p gooncave-core --lib sync::tests::large_import_memory -- --ignored`.
    #[test]
    #[ignore = "measures process memory; run alone"]
    fn large_import_memory() {
        const PEAK_LIMIT_MIB: u64 = 150;
        const RETAINED_LIMIT_MIB: u64 = 120;
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        // About 760,000 records, the size of a large real backup.
        let bytes = large_backup(30_000, 23);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let worker = db.clone();
        let result = runtime.block_on(async {
            db.call(move |c| import_backup(c, &worker.sync, &bytes))
                .await
                .unwrap()
        });
        assert!(result["waiting"].as_u64().unwrap() > 300_000, "{result}");
        let library = db.library().root.clone();
        for n in 0..3 {
            // Each new file is a local change that tries the waiting records again.
            std::fs::write(library.join(format!("new-{n}.txt")), b"not media").unwrap();
            let worker = db.clone();
            runtime
                .block_on(db.call(move |c| {
                    c.execute(&format!("UPDATE files SET updated_at = {NOW}"), [])?;
                    apply_pending(c, &worker.sync)
                }))
                .unwrap();
        }
        let (retained, peak) = memory();
        println!("import {result}: resident {retained} MiB, peak {peak} MiB");
        assert!(peak < PEAK_LIMIT_MIB, "peak {peak} MiB");
        assert!(retained < RETAINED_LIMIT_MIB, "resident {retained} MiB");
    }
}
