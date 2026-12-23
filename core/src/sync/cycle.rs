//! One sync cycle: stamp local changes, merge what is new in the folder, send what it lacks, and
//! back it up once a day.

use super::*;

/// Like [`Database::call`] for the writes of a cycle. A write that started goes on when the
/// cycle stops, and [`Job::stop_cycle`] waits for it: records of the old folder written after
/// the change would count as records of the new one.
pub(super) async fn write_call<T, F>(db: &Database, operation: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
{
    let writing = db.sync.writing.clone().lock_owned().await;
    db.call(move |c| {
        let _writing = writing;
        operation(c)
    })
    .await
}

/// Records written at once from a folder. Every screen waits during a write.
const WRITE_BATCH: usize = 2_000;

/// Marks the waiting records that say what this device already has as applied, all in one
/// comparison. Applying them one by one takes minutes on a device that joins a folder with its
/// own library, for example after it disconnected.
pub(super) async fn mark_equal_applied(db: &Database) -> Result<()> {
    let equal = db
        .background_read(|c| {
            let waiting: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_records WHERE applied = 0)",
                [],
                |r| r.get(0),
            )?;
            if !waiting {
                return Ok(Vec::new());
            }
            let mut flags = compare(c, &Dirty::all())?.flags;
            flags.retain(|(_, applied)| *applied);
            // In key order each write touches few pages of the table.
            flags.sort_unstable();
            Ok(flags)
        })
        .await?;
    let mut equal = equal.into_iter().peekable();
    while equal.peek().is_some() {
        let flags = equal.by_ref().take(WRITE_BATCH).collect();
        let changes = Changes {
            flags,
            ..Changes::default()
        };
        write_call(db, move |c| write(c, "", changes)).await?;
    }
    Ok(())
}

/// Stamps the kinds whose tables were written since the last stamp.
pub(super) async fn stamp_dirty(db: &Database, at: String) -> Result<()> {
    let job = db.sync.clone();
    let dirty = db.call(move |_| Ok(job.take_dirty())).await?;
    let result = async {
        let changes = db.background_read(move |c| compare(c, &dirty)).await?;
        write_call(db, move |c| write(c, &at, changes)).await
    }
    .await;
    if result.is_err() {
        db.sync.mark_all_dirty();
    }
    result
}

/// What is new in the folder, when this device knows what it held and owes it nothing.
async fn look(db: &Database, folder: &Folder, place: &str) -> Result<Option<News>> {
    if db.sync.pending_upload.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let Some(known) = folder_state(db, place).await? else {
        return Ok(None);
    };
    let news = read_folder(folder, Some(known.clone())).await?;
    // A note can move the state although nothing is new.
    if news.is_empty() && news.state != known {
        save_folder_state(db, place, &news.state, false).await?;
    }
    Ok(Some(news))
}

/// Returns whether it did more than find the folder unchanged.
pub(super) async fn cycle(
    db: &Database,
    folder: &Folder,
    place: &str,
    trigger: Trigger,
) -> Result<bool> {
    let job = &db.sync;
    let mut early = match trigger {
        Trigger::Check => look(db, folder, place).await?,
        _ => None,
    };
    if early.as_ref().is_some_and(News::is_empty) {
        // Local changes stay counted and keep their own pace.
        return Ok(false);
    }
    job.changed.store(false, Ordering::Relaxed);
    let mut first = never_applied(db).await?;
    if first {
        // Nothing stored to compare with: every kind has to be stamped, and the folder read.
        job.mark_all_dirty();
        forget_folder_state(db).await?;
        early = None;
    } else {
        // A device joining a folder takes the folder's version of shared records first; stamping
        // first would make every local record newer than the folder's.
        stamp_dirty(db, now()).await?;
    }
    apply_pending_in_steps(db).await?;
    let owes = owes(db).await?;
    job.pending_upload.store(owes, Ordering::Relaxed);
    if matches!(trigger, Trigger::Change | Trigger::Leave) && !owes {
        return Ok(true);
    }
    for _ in 0..ATTEMPTS {
        let started = Instant::now();
        let news = match early.take() {
            Some(news) => news,
            None => read_folder(folder, folder_state(db, place).await?).await?,
        };
        let merged = merge_news(db, folder, place, news).await?;
        let read = started.elapsed();
        if first {
            mark_equal_applied(db).await?;
        }
        let applied = apply_pending_in_steps(db).await?;
        if applied > 0 {
            eprintln!(
                "[developer] Sync read the folder in {:.1} s and applied {applied} changes of other devices in {:.1} s.",
                read.as_secs_f32(),
                (started.elapsed() - read).as_secs_f32()
            );
        }
        if std::mem::take(&mut first) {
            stamp_dirty(db, now()).await?;
        }
        if send(db, folder, place, merged, trigger).await? {
            job.pending_upload.store(false, Ordering::Relaxed);
            return Ok(true);
        }
        forget_folder_state(db).await?;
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

/// Whether the folder lacks records this device noted.
async fn owes(db: &Database) -> Result<bool> {
    db.call(|c| Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM sync_unsent)", [], |r| r.get(0))?))
        .await
}

/// The folder after this device merged what it held.
pub(super) struct Merged {
    pub(super) state: FolderState,
    /// The folder has no snapshot.
    absent: bool,
    /// It needs a new snapshot now: it has none, a damaged one, or several left by uploads at the
    /// same moment.
    broken: bool,
}

/// Sends what the folder lacks: in a small file, or in a new snapshot when that is due. Returns
/// `false` when another device replaced the snapshot first and the folder has to be read again.
async fn send(
    db: &Database,
    folder: &Folder,
    place: &str,
    merged: Merged,
    trigger: Trigger,
) -> Result<bool> {
    let Merged {
        mut state,
        absent,
        broken,
    } = merged;
    let mut whole = broken;
    if !whole {
        match db.background_read(unsent).await? {
            Unsent::Nothing => {}
            Unsent::TooMany => whole = true,
            Unsent::Changes(body) => {
                put_changes(folder, &mut state, body).await?;
                save_folder_state(db, place, &state, true).await?;
            }
        }
    }
    let leaving = trigger == Trigger::Leave;
    // The changes are safe in the folder: folding them can wait for a network without a price.
    let fold = !whole && !leaving && crate::best_quality::on_unmetered() && state.fold_due();
    let mut body = None;
    if whole || fold {
        body = write_snapshot(db, folder, place, state, absent, fold).await?;
        if body.is_none() {
            return Ok(false);
        }
    }
    if !leaving {
        backup(db, folder, body).await?;
    }
    Ok(true)
}

/// Writes every record as the new snapshot and clears away the files it holds. Returns it, or
/// `None` when another device replaced the snapshot first. `fold` says it holds nothing the
/// folder did not.
async fn write_snapshot(
    db: &Database,
    folder: &Folder,
    place: &str,
    old: FolderState,
    absent: bool,
    fold: bool,
) -> Result<Option<Vec<u8>>> {
    let body = db.background_read(snapshot).await?;
    let condition = match &old.etag {
        _ if absent => Condition::Absent,
        Some(etag) => Condition::Matches(etag),
        // A server without ETags cannot detect a concurrent write; the next merge repairs it.
        None => Condition::Any,
    };
    let Put::Written(etag) = folder
        .put(SNAPSHOT, temporary(), body.clone(), condition)
        .await?
    else {
        return Ok(None);
    };
    let mut new = FolderState {
        etag,
        ..FolderState::default()
    };
    save_folder_state(db, place, &new, true).await?;
    clear_folded(folder, &old, &mut new, fold).await;
    save_folder_state(db, place, &new, false).await?;
    Ok(Some(body))
}

/// Stores the records of the folder that are newer than this device's, and notes the ones the
/// folder lacks. Several versions of the snapshot are all merged.
pub(super) async fn merge_news(
    db: &Database,
    folder: &Folder,
    place: &str,
    news: News,
) -> Result<Merged> {
    let News {
        snapshots,
        changes,
        state,
    } = news;
    let whole = snapshots.is_some();
    let mut files = snapshots.unwrap_or_default();
    let versions = files.len();
    files.extend(changes);
    let files = Arc::new(files);
    let read = || {
        let files = files.clone();
        db.background_read(move |c| match whole {
            true => compare_folder(c, &files),
            false => compare_files(c, &files),
        })
    };
    let mut broken = whole && versions != 1;
    if !files.is_empty() {
        let mut incoming = read().await?;
        for index in &incoming.damaged {
            eprintln!(
                "[developer] A damaged sync file had {} bytes; the folder's version is {}",
                files[*index].len(),
                state.etag.as_deref().unwrap_or("none")
            );
        }
        // What cannot be read is lost either way: take the latest readable backup, then replace
        // the damaged file with everything this device holds. The device that wrote damaged
        // changes sends them again, because its upload failed.
        if incoming.damaged.iter().any(|index| *index < versions) {
            eprintln!("The sync file is damaged; rebuilding it from the latest backup.");
            broken = true;
            save_batches(db, latest_backup(db, folder).await?).await?;
            // The backup can be older than the changes beside the damaged file.
            incoming = read().await?;
        }
        save_batches(db, incoming.newer).await?;
        if !broken && !incoming.lacking.is_empty() {
            write_call(db, move |c| {
                let tx = c.transaction()?;
                for id in &incoming.lacking {
                    owe(&tx, id)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        }
    }
    // Last, so a cycle that stops before reads the same files again.
    if !broken {
        save_folder_state(db, place, &state, false).await?;
    }
    Ok(Merged {
        state,
        absent: whole && versions == 0,
        broken,
    })
}

async fn save_batches(db: &Database, newer: Vec<Remote>) -> Result<()> {
    let mut newer = newer.into_iter().peekable();
    while newer.peek().is_some() {
        let batch = newer.by_ref().take(WRITE_BATCH).collect();
        write_call(db, move |c| save_newer(c, batch)).await?;
    }
    Ok(())
}

pub(super) fn newer_format() -> Error {
    Error::Remote(
        "Another device synced with a newer GoonCave. Update GoonCave on this device to keep syncing."
            .into(),
    )
}

/// The records of the newest backup this device can read; none when no backup is readable.
pub(super) async fn latest_backup(db: &Database, folder: &Folder) -> Result<Vec<Remote>> {
    let mut names = folder.list(BACKUPS).await?;
    names.retain(|name| name.ends_with(".json.gz"));
    names.sort();
    for name in names.iter().rev() {
        let Fetched::Found(mut versions, _) = folder.get(&format!("{BACKUPS}{name}"), None).await?
        else {
            continue;
        };
        // Several backups of one day hold the same library; any of them will do.
        let Some(bytes) = versions.pop() else {
            continue;
        };
        let incoming = db
            .background_read(move |c| compare_files(c, &[bytes]))
            .await?;
        if incoming.damaged.is_empty() {
            return Ok(incoming.newer);
        }
        eprintln!("Sync backup {name} is damaged too; trying an older one.");
    }
    Ok(Vec::new())
}

/// Writes today's backup once a day and keeps the latest [`KEEP_BACKUPS`].
pub(super) async fn backup(db: &Database, folder: &Folder, body: Option<Vec<u8>>) -> Result<()> {
    let today = now()[..10].to_owned();
    let last = db
        .call(|c| read_setting(c, BACKUP_KEY, &Value::Null))
        .await?;
    if last.as_str() == Some(today.as_str()) {
        return Ok(());
    }
    let body = match body {
        Some(body) => body,
        None => db.background_read(snapshot).await?,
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
    write_call(db, move |c| write_setting(c, BACKUP_KEY, &json!(today))).await
}

/// A new path for an upload. [`prune`] reads the date to find what a cut upload left.
pub(super) fn temporary() -> String {
    format!(
        "{FOLDER}{UPLOAD}{}-{}.tmp",
        &now()[..10],
        uuid::Uuid::new_v4()
    )
}

/// Keeps the latest [`KEEP_BACKUPS`] and deletes unfinished uploads more than a day old; a
/// newer one may still be another device's upload.
pub(super) async fn prune(folder: &Folder) -> Result<()> {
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
