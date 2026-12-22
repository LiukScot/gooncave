//! One sync cycle: stamp local changes, merge the folder's snapshot, back it up and prune old backups.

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

/// Records written at once from a folder's snapshot. Every screen waits during a write.
const WRITE_BATCH: usize = 2_000;

/// Marks the waiting records that say what this device already has as applied, all in one
/// comparison. Applying them one by one takes minutes on a device that joins a folder with its
/// own library, for example after it disconnected.
pub(super) async fn mark_equal_applied(db: &Database) -> Result<()> {
    let equal = db
        .sync_read(|c| {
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
pub(super) async fn stamp_dirty(db: &Database, at: String) -> Result<bool> {
    let job = db.sync.clone();
    let dirty = db.call(move |_| Ok(job.take_dirty())).await?;
    let result = async {
        let changes = db.sync_read(move |c| compare(c, &dirty)).await?;
        write_call(db, move |c| write(c, &at, changes)).await
    }
    .await;
    if result.is_err() {
        db.sync.mark_all_dirty();
    }
    result
}

/// What the folder holds now, when this device knows what it held and owes it nothing.
async fn look(job: &Job, folder: &Folder, place: &str) -> Result<Option<Fetched>> {
    let known = job.known_etag(place);
    if known.is_none() || job.pending_upload.load(Ordering::Relaxed) {
        return Ok(None);
    }
    folder.get(SNAPSHOT, known.as_deref()).await.map(Some)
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
        Trigger::Check => look(job, folder, place).await?,
        _ => None,
    };
    if matches!(early, Some(Fetched::Unchanged)) {
        // Local changes stay counted and keep their own pace.
        return Ok(false);
    }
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
        return Ok(true);
    }
    let mut first = fresh;
    for _ in 0..ATTEMPTS {
        let started = Instant::now();
        let known = job.known_etag(place);
        let fetched = match early.take() {
            Some(fetched) => fetched,
            None => folder.get(SNAPSHOT, known.as_deref()).await?,
        };
        let (mut behind, absent, etag) = match fetched {
            // The folder still holds exactly the records this device had then; only the
            // changes stamped since are new.
            Fetched::Unchanged => (job.pending_upload.load(Ordering::Relaxed), false, known),
            fetched => merge_snapshot(db, folder, fetched).await?,
        };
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
        if first {
            first = false;
            behind |= stamp_dirty(db, now()).await?;
        }
        behind |= absent;
        if !behind {
            job.pending_upload.store(false, Ordering::Relaxed);
            job.set_in_step(place, etag);
            backup(db, folder, None).await?;
            return Ok(true);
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
                backup(db, folder, Some(body)).await?;
                return Ok(true);
            }
            Put::Stale => job.set_in_step(place, None),
        }
    }
    Err(Error::Remote(
        "Another device kept changing the sync folder. GoonCave will try again shortly.".into(),
    ))
}

/// Whether this device has never applied a record, as on its first cycle with a folder.
pub(super) async fn never_applied(db: &Database) -> Result<bool> {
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
/// Several versions, left by uploads at the same moment, are all merged, and the folder then
/// needs one that holds them together.
pub(super) async fn merge_snapshot(
    db: &Database,
    folder: &Folder,
    fetched: Fetched,
) -> Result<(bool, bool, Option<String>)> {
    let absent = matches!(fetched, Fetched::Missing);
    let (versions, etag) = match fetched {
        Fetched::Found(versions, etag) => (versions.into_iter().map(Some).collect(), etag),
        _ => (vec![None], None),
    };
    let mut behind = versions.len() > 1;
    for bytes in versions {
        behind |= merge_version(db, folder, bytes, etag.as_deref()).await?;
    }
    Ok((behind, absent, etag))
}

/// Merges one version of the snapshot, `None` for a folder without one. Returns whether it
/// lacks records of this device.
async fn merge_version(
    db: &Database,
    folder: &Folder,
    bytes: Option<Vec<u8>>,
    etag: Option<&str>,
) -> Result<bool> {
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
                etag.unwrap_or("none")
            );
            (latest_backup(db, folder).await?, true)
        }
        Err(Unreadable::Newer) => return Err(newer_format()),
    };
    let mut newer = newer.into_iter().peekable();
    while newer.peek().is_some() {
        let batch = newer.by_ref().take(WRITE_BATCH).collect();
        write_call(db, move |c| save_newer(c, batch)).await?;
    }
    Ok(behind)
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
