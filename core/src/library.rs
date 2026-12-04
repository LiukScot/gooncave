use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        LazyLock, Mutex,
    },
    time::{Duration, SystemTime},
};

use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::{
    db::{Database, OWNER_ID},
    media::{self, MediaKind},
    Error, Result,
};

mod indexing;
mod scanning;
pub use scanning::scan;
pub(crate) use {indexing::*, scanning::*};

/// How often the library folder is checked for added, changed and removed files.
pub const RESCAN_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

/// File versions processed in this run, as `(path, size, mtime)`. An unchanged file without a
/// thumbnail is retried after a restart, not on every rescan.
static THUMBNAIL_RETRIED: LazyLock<Mutex<HashSet<(String, i64, String)>>> =
    LazyLock::new(Mutex::default);

/// What the library scan reports while it runs.
#[derive(Default)]
pub(crate) struct Progress {
    pub(crate) running: AtomicBool,
    /// Every scan holds it shared. Freeing an original takes it alone, so no scan reads a row
    /// whose file leaves while it runs.
    pub(crate) lock: tokio::sync::RwLock<()>,
    /// Media files found on disk by the latest walk of each folder, by folder id.
    found: Mutex<HashMap<String, u64>>,
}

impl Progress {
    pub(crate) fn found(&self) -> u64 {
        self.found
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .sum()
    }
}

/// `2026-01-31T12:00:00.123Z`, the reference backend's timestamp format, truncated to milliseconds.
pub(crate) fn iso_millis(time: SystemTime) -> String {
    let time = time::OffsetDateTime::from(time);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        time.year(),
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute(),
        time.second(),
        time.millisecond()
    )
}

pub(crate) struct Known {
    id: String,
    size: i64,
    mtime: String,
    sha256: String,
    thumb: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
}

pub(crate) struct Scanned {
    path: String,
    size: i64,
    pub(crate) mtime: String,
    pub(crate) sha256: String,
    phash: Option<String>,
    kind: MediaKind,
    probe: media::Probe,
    pub(crate) thumb: Option<String>,
}

/// Runs a full scan now, again shortly after files change in the library, and every
/// [`RESCAN_INTERVAL`] in case a change notice was missed, until the task is dropped.
pub async fn watch(database: Database) {
    let (changed, mut changes) = tokio::sync::mpsc::unbounded_channel();
    // Dropping the watcher stops the notices, so it lives as long as this task.
    let _watcher = watch_changes(&database.library().root, changed);
    loop {
        let started = tokio::time::Instant::now();
        if let Err(error) = scan(&database).await {
            eprintln!("Library scan failed: {error}");
        }
        tokio::select! {
            _ = tokio::time::sleep(RESCAN_INTERVAL) => {}
            Some(()) = changes.recv() => {
                // A copy arrives in many writes; scan once they settle. While a sync keeps
                // writing downloads, which it indexes itself, scan at most once per gap.
                let settled = tokio::time::Instant::now() + CHANGE_SETTLE;
                tokio::time::sleep_until(settled.max(started + CHANGE_GAP)).await;
                while changes.try_recv().is_ok() {}
            }
        }
    }
}

const CHANGE_SETTLE: Duration = Duration::from_secs(2);
const CHANGE_GAP: Duration = Duration::from_secs(10);

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
fn watch_changes(
    root: &Path,
    changed: tokio::sync::mpsc::UnboundedSender<()>,
) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| !event.kind.is_access()) {
            let _ = changed.send(());
        }
    });
    let watched = watcher.and_then(|mut watcher| {
        watcher.watch(root, notify::RecursiveMode::Recursive)?;
        Ok(watcher)
    });
    watched
        .inspect_err(|error| {
            eprintln!(
                "Cannot watch {} for changes, rescanning every {}s: {error}",
                root.display(),
                RESCAN_INTERVAL.as_secs()
            );
        })
        .ok()
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn watch_changes(_root: &Path, _changed: tokio::sync::mpsc::UnboundedSender<()>) -> Option<()> {
    None
}

#[cfg(test)]
mod tests;
