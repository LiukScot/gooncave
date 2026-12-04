//! Manual backups: exporting and importing every record as one file.

use super::*;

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

pub(super) fn applied_and_waiting(c: &mut Connection, job: &Job) -> Result<Value> {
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
