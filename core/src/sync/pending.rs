//! Applying the records that wait for their files, sites or originals, in bounded passes.

use super::*;

/// Waiting records read at once; bounds memory however many records wait.
pub(super) const APPLY_BATCH: i64 = 5_000;

/// What decides whether a waiting record can apply: the waiting records themselves, the files,
/// the sites and the originals the folder holds. Equal values mean another pass would apply nothing.
pub(super) fn waiting_on(c: &Connection) -> Result<String> {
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
pub(super) struct ApplyPass {
    pub(super) started: bool,
    pub(super) kind: usize,
    pub(super) after: String,
    pub(super) applied: usize,
    /// `Job::last_change` when the pass started.
    pub(super) changes_at_start: u64,
}

/// How long one step of a pass holds the database. A pass over a large folder takes minutes,
/// and every screen of the app waits while a step runs.
pub(super) const APPLY_STEP: Duration = Duration::from_millis(200);

/// Applies every waiting record this device can apply now, holding the database throughout.
pub(super) fn apply_pending(c: &mut Connection, job: &Job) -> Result<usize> {
    let mut pass = ApplyPass::default();
    while !apply_step(c, job, &mut pass, None)? {}
    Ok(pass.applied)
}

/// Like [`apply_pending`], in short steps that let the rest of the app use the database.
pub(super) async fn apply_pending_in_steps(db: &Database) -> Result<usize> {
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
            // Outside the pass, so what moves counts as a change to upload.
            if pass.applied > 0 {
                db.call(crate::best_quality::realign).await?;
            }
            return Ok(pass.applied);
        }
    }
}

/// Deletes the thumbnails the records applied so far freed, unless a row uses them again.
pub(super) async fn remove_freed_thumbnails(db: &Database) -> Result<()> {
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
pub(super) fn apply_step(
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
pub(super) fn pass_needed(c: &Connection, job: &Job) -> Result<bool> {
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
pub(super) fn apply_kinds(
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
pub(super) fn apply_kind(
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
pub(super) fn waiting_batch(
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
pub(super) fn apply_record(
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
