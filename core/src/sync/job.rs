//! The in-memory sync job: which kinds changed since the last stamp, and the cycle lock.

use super::*;

/// What changed since the last stamp.
#[derive(Debug, PartialEq)]
pub(super) struct Dirty {
    /// Kinds compared whole.
    pub(super) kinds: HashSet<&'static str>,
    /// Files whose records of [`FILE_KINDS`] are compared; `None` compares every file.
    pub(super) files: Option<HashSet<String>>,
}

impl Dirty {
    pub(super) fn all() -> Self {
        Self {
            kinds: KINDS.iter().copied().collect(),
            files: None,
        }
    }

    pub(super) fn none() -> Self {
        Self {
            kinds: HashSet::new(),
            files: Some(HashSet::new()),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.files.as_ref().is_some_and(HashSet::is_empty)
    }
}

pub(crate) struct Job {
    pub(super) changed: AtomicBool,
    pub(super) last_change: AtomicU64,
    /// When [`watch`] last read the folder, in wall time: the monotonic clock stops while an
    /// iPhone sleeps, and the first look after a long sleep must read at once.
    pub(super) last_read: AtomicU64,
    /// Set while a cycle applies remote records, so its own writes do not count as changes.
    pub(super) applying: AtomicBool,
    /// Local changes were stamped but not uploaded yet.
    pub(super) pending_upload: AtomicBool,
    /// It starts full so the first stamp compares all.
    pub(super) dirty: Mutex<Dirty>,
    /// A folder (address and user) and the ETag of its snapshot when that held exactly this
    /// device's records, so an unchanged snapshot is not downloaded and merged again.
    pub(super) in_step: Mutex<Option<(String, String)>>,
    pub(crate) wake: tokio::sync::Notify,
    /// Held by a cycle, by connecting or disconnecting a folder and by the manual imports, so a
    /// cycle never overwrites imported records between its read of the folder and its save.
    pub(crate) running: tokio::sync::Mutex<()>,
    /// Asks the running cycle to stop. See [`Job::stop_cycle`].
    pub(super) stop: tokio::sync::watch::Sender<()>,
    /// Held by each write of a cycle until it ends, also when the cycle stops first.
    pub(super) writing: Arc<tokio::sync::Mutex<()>>,
    pub(super) status: Mutex<Value>,
    /// The client of the connected Google Drive folder.
    pub(super) drive: Mutex<Option<Arc<crate::drive::Drive>>>,
    pub(super) sign_in: Mutex<google_drive::SignIn>,
    /// What the waiting records depended on after the last pass that left some waiting.
    pub(super) waited_on: Mutex<Option<String>>,
    /// Thumbnails of rows that applied records forgot, deleted from disk after the next stepped
    /// pass: the database thread cannot wait on file deletions.
    pub(super) freed_thumbnails: Mutex<Vec<String>>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            changed: AtomicBool::new(false),
            last_change: AtomicU64::new(0),
            last_read: AtomicU64::new(0),
            applying: AtomicBool::new(false),
            pending_upload: AtomicBool::new(false),
            dirty: Mutex::new(Dirty::all()),
            in_step: Mutex::new(None),
            wake: tokio::sync::Notify::new(),
            running: tokio::sync::Mutex::new(()),
            stop: tokio::sync::watch::Sender::new(()),
            writing: Arc::default(),
            status: Mutex::new(json!({"state": "off", "lastSyncAt": null, "error": null})),
            drive: Mutex::default(),
            sign_in: Mutex::default(),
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

    /// Stops the running cycle and returns once it writes nothing more. A first cycle with a
    /// large folder takes minutes, and whoever connects or disconnects one must not wait for it.
    /// No cycle runs while the returned guard is held.
    pub(super) async fn stop_cycle(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let mut running = std::pin::pin!(self.running.lock());
        let guard = tokio::select! {
            biased;
            guard = &mut running => guard,
            // In line for the lock already, so the cycle that starts over comes after this.
            () = std::future::ready(()) => {
                self.stop.send_replace(());
                running.await
            }
        };
        drop(self.writing.lock().await);
        guard
    }

    /// Called by the triggers of [`track_files`] with the hash of each written file.
    pub(super) fn file_written(&self, sha: String) {
        if let Some(files) = &mut self.dirty.lock().unwrap_or_else(|p| p.into_inner()).files {
            files.insert(sha);
        }
    }

    /// What to compare, emptying it. Call it on the main connection: while that is held no
    /// write is half done, so the stamp that follows reads every write counted here.
    pub(super) fn take_dirty(&self) -> Dirty {
        std::mem::replace(
            &mut *self.dirty.lock().unwrap_or_else(|p| p.into_inner()),
            Dirty::none(),
        )
    }

    pub(super) fn known_etag(&self, place: &str) -> Option<String> {
        self.in_step
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .filter(|(at, _)| at == place)
            .map(|(_, etag)| etag.clone())
    }

    pub(super) fn set_in_step(&self, place: &str, etag: Option<String>) {
        *self.in_step.lock().unwrap_or_else(|p| p.into_inner()) =
            etag.map(|etag| (place.to_owned(), etag));
    }

    pub(super) fn mark_all_dirty(&self) {
        *self.dirty.lock().unwrap_or_else(|p| p.into_inner()) = Dirty::all();
    }

    /// How long after the last cycle the next automatic upload waits.
    pub(super) fn gap(&self) -> Duration {
        let dirty = self.dirty.lock().unwrap_or_else(|p| p.into_inner());
        let only_read_marks = dirty.kinds.iter().all(|kind| *kind == "read_post")
            && dirty.files.as_ref().is_some_and(HashSet::is_empty)
            && !self.pending_upload.load(Ordering::Relaxed);
        if only_read_marks {
            READ_MARK_GAP
        } else {
            CHANGE_GAP
        }
    }

    pub(super) fn due(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
            && millis().saturating_sub(self.last_change.load(Ordering::Relaxed))
                >= QUIET.as_millis() as u64
    }

    /// Whether the folder should be asked for the changes of other devices. A clock set back
    /// counts as time passed, or the reads would stop until it catches up.
    pub(super) fn read_due(&self, unmetered: bool) -> bool {
        let gap = if unmetered { CHANGE_GAP } else { METERED_GAP };
        millis().abs_diff(self.last_read.load(Ordering::Relaxed)) >= gap.as_millis() as u64
    }

    pub(super) fn set_status(&self, patch: Value) {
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
