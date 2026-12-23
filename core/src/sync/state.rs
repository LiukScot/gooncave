//! The records this device last shared, and what changed since.

use super::*;

// ---- Stored state ------------------------------------------------------------------------

pub(super) struct Stored {
    pub(super) data: Option<String>,
    pub(super) at: String,
    /// 1 applied, 0 waiting, 2 set aside (see the `0022` migration), 3 removed with its site.
    pub(super) applied: i64,
}

pub(super) fn stored(tx: &Connection) -> Result<HashMap<(String, String), Stored>> {
    stored_kinds(tx, &KINDS.iter().copied().collect())
}

pub(super) fn stored_kinds(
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
pub(super) fn stored_files(
    tx: &Connection,
    files: &[String],
) -> Result<HashMap<(String, String), Stored>> {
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

pub(super) fn read_stored(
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

pub(super) fn save(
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

/// Notes that the folder does not hold this record of the device yet.
pub(super) fn owe(tx: &Transaction, (kind, key): &(String, String)) -> Result<()> {
    tx.prepare_cached("INSERT OR IGNORE INTO sync_unsent (kind, record_key) VALUES (?1, ?2)")?
        .execute([kind, key])?;
    Ok(())
}

/// What a stamp writes: records to save (`None` marks a deletion) and `applied` flags to set.
#[derive(Default)]
pub(super) struct Changes {
    pub(super) saves: Vec<((String, String), Option<String>)>,
    pub(super) flags: Vec<((String, String), bool)>,
}

/// Compares the `dirty` records with the stored ones. Only reads, so it runs on the
/// background connection; call it inside one transaction, or a file removed midway looks deleted.
pub(super) fn compare(c: &Connection, dirty: &Dirty) -> Result<Changes> {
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
pub(super) const FILE_BATCH: usize = 256;

/// Every file with local or applied stored records of [`FILE_KINDS`].
pub(super) fn every_file(c: &Connection) -> Result<Vec<String>> {
    let mut statement = c.prepare(&format!(
        "SELECT sha256 FROM files UNION SELECT sha256 FROM wd14_results UNION SELECT sha256 FROM trash
         UNION SELECT old_sha256 FROM file_replacements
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
pub(super) fn diff(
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
pub(super) fn chosen_at(data: &Value) -> Option<&str> {
    let at = data.get("changedAt")?.as_str()?;
    let time = time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339);
    (iso_millis(SystemTime::from(time.ok()?)) == at).then_some(at)
}

/// The change time of a record written or imported at `at`. A favorite choice keeps the time it
/// was made: one that comes late, from a device long offline or a backup, must not undo a later
/// one.
pub(super) fn change_time(kind: &str, data: Option<&str>, at: &str) -> String {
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

/// Stamps `changes` with `at` and notes the changed records as unsent.
pub(super) fn write(c: &mut Connection, at: &str, changes: Changes) -> Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (id, data) in &changes.saves {
        let at = change_time(&id.0, data.as_deref(), at);
        save(&tx, id, data.as_deref(), &at, true)?;
        owe(&tx, id)?;
    }
    for (id, applied) in &changes.flags {
        tx.prepare_cached(
            "UPDATE sync_records SET applied = ?3 WHERE kind = ?1 AND record_key = ?2",
        )?
        .execute(params![id.0, id.1, applied])?;
    }
    tx.commit()?;
    Ok(())
}
