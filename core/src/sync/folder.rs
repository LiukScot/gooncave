//! What the folder holds: the snapshot with every record, and small files with the changes made
//! since. Devices send and read the small files; now and then one device folds them into a new
//! snapshot.

use super::*;
use futures_util::{StreamExt, TryStreamExt};
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;

/// The start of the name of a file with changes; when it was written follows, in milliseconds.
pub(super) const CHANGES: &str = "changes-";
/// The start of the name of a [`Folded`] note.
pub(super) const FOLDED: &str = "folded-";
/// Changes older than this are folded: a new device reads each file with its own requests.
const FOLD_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// About a sixth of the snapshot of a library with a million records.
const FOLD_BYTES: u64 = 5 << 20;
const FOLD_FILES: usize = 200;
/// Files with changes read at once.
const PARALLEL_READS: usize = 4;

/// What this device has already merged from the folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FolderState {
    /// The version of the snapshot; `None` when the folder does not give one.
    pub(super) etag: Option<String>,
    /// The size of each file with changes, by name, and the notes already read.
    pub(super) files: BTreeMap<String, u64>,
}

impl FolderState {
    /// Whether the changes have grown enough to be folded into a new snapshot.
    pub(super) fn fold_due(&self) -> bool {
        let changes = || self.files.iter().filter(|(name, _)| is(name, CHANGES));
        let old = |name: &str| {
            written_at(name)
                .is_some_and(|at| millis().saturating_sub(at) >= FOLD_AGE.as_millis() as u64)
        };
        changes().count() >= FOLD_FILES
            || changes().map(|(_, size)| size).sum::<u64>() >= FOLD_BYTES
            || changes().any(|(name, _)| old(name))
    }
}

/// Tells the devices that had merged the snapshot `from` and every file in `files` that the
/// snapshot `to` holds nothing else, so they do not download it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Folded {
    from: String,
    to: String,
    files: Vec<String>,
}

/// What the folder holds that this device has not merged.
pub(super) struct News {
    /// Every version of the snapshot, none when the folder has no snapshot; `None` when this
    /// device already merged it.
    pub(super) snapshots: Option<Vec<Vec<u8>>>,
    pub(super) changes: Vec<Vec<u8>>,
    /// The state once all of it is merged.
    pub(super) state: FolderState,
}

impl News {
    pub(super) fn is_empty(&self) -> bool {
        self.snapshots.is_none() && self.changes.is_empty()
    }
}

fn is(name: &str, start: &str) -> bool {
    name.starts_with(start) && name.ends_with(".json.gz")
}

fn written_at(name: &str) -> Option<u64> {
    name.strip_prefix(CHANGES)?.split('-').next()?.parse().ok()
}

fn new_name(start: &str) -> String {
    // Padded, so names sort by time.
    format!("{start}{:013}-{}.json.gz", millis(), uuid::Uuid::new_v4())
}

/// One small file; `None` when it was folded meanwhile.
async fn small(folder: &Folder, name: &str) -> Result<Option<Vec<u8>>> {
    match folder.get(&format!("{FOLDER}{name}"), None).await? {
        Fetched::Found(mut versions, _) => Ok(versions.pop()),
        _ => Ok(None),
    }
}

/// Follows the newest note in `notes` when it speaks about what this device merged.
async fn follow(folder: &Folder, state: &mut FolderState, notes: &[String]) -> Result<()> {
    let Some(newest) = notes.last() else {
        return Ok(());
    };
    let Some(bytes) = small(folder, newest).await? else {
        return Ok(());
    };
    let note: Folded = match serde_json::from_reader(GzDecoder::new(bytes.as_slice())) {
        Ok(note) => note,
        Err(error) => {
            eprintln!("[developer] A note in the sync folder cannot be read, so the sync file is read whole: {error}");
            return Ok(());
        }
    };
    if state.etag.as_ref() == Some(&note.from)
        && note.files.iter().all(|name| state.files.contains_key(name))
    {
        state.etag = Some(note.to);
        state.files.retain(|name, _| !note.files.contains(name));
    }
    Ok(())
}

/// Reads what is new since `known`, or everything without it.
pub(super) async fn read_folder(folder: &Folder, known: Option<FolderState>) -> Result<News> {
    // Listed before the snapshot is read: changes folded in between are then in the snapshot.
    let mut names = folder.list(FOLDER).await?;
    names.sort();
    let mut state = known.unwrap_or_default();
    let notes: Vec<String> = names
        .iter()
        .filter(|name| is(name, FOLDED) && !state.files.contains_key(*name))
        .cloned()
        .collect();
    if state.etag.is_some() {
        follow(folder, &mut state, &notes).await?;
    }
    let snapshots = match folder.get(SNAPSHOT, state.etag.as_deref()).await? {
        Fetched::Unchanged => None,
        Fetched::Found(versions, etag) => {
            state = FolderState {
                etag,
                files: BTreeMap::new(),
            };
            Some(versions)
        }
        Fetched::Missing => {
            state = FolderState::default();
            Some(Vec::new())
        }
    };
    state.files.extend(notes.into_iter().map(|name| (name, 0)));
    let unread = names
        .into_iter()
        .filter(|name| is(name, CHANGES) && !state.files.contains_key(name));
    let read: Vec<(String, Option<Vec<u8>>)> = futures_util::stream::iter(unread)
        .map(|name| async move { Ok::<_, Error>((name.clone(), small(folder, &name).await?)) })
        .buffered(PARALLEL_READS)
        .try_collect()
        .await?;
    let mut changes = Vec::new();
    for (name, bytes) in read {
        // One folded meanwhile stays out of the state: the next read finds the new snapshot.
        let Some(bytes) = bytes else { continue };
        state.files.insert(name, bytes.len() as u64);
        changes.push(bytes);
    }
    Ok(News {
        snapshots,
        changes,
        state,
    })
}

/// Sends one file with changes and adds it to `state`.
pub(super) async fn put_changes(
    folder: &Folder,
    state: &mut FolderState,
    body: Vec<u8>,
) -> Result<()> {
    let name = new_name(CHANGES);
    let size = body.len() as u64;
    put_new(folder, &name, body).await?;
    state.files.insert(name, size);
    Ok(())
}

async fn put_new(folder: &Folder, name: &str, body: Vec<u8>) -> Result<()> {
    let path = format!("{FOLDER}{name}");
    match folder
        .put(&path, temporary(), body, Condition::Absent)
        .await?
    {
        Put::Written(_) => Ok(()),
        Put::Stale => Err(Error::Remote(
            "The sync folder already has a file with a new upload's name. Try again.".into(),
        )),
    }
}

/// Clears away the files a new snapshot holds, `old.files`. `merged` says the snapshot holds
/// nothing beyond what `old` names, which a note then tells the other devices. The snapshot is
/// already in the folder, so a failure here costs only space or a download.
pub(super) async fn clear_folded(
    folder: &Folder,
    old: &FolderState,
    new: &mut FolderState,
    merged: bool,
) {
    let result = async {
        if let (true, Some(from), Some(to)) = (merged, &old.etag, &new.etag) {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            let note = Folded {
                from: from.clone(),
                to: to.clone(),
                files: old
                    .files
                    .keys()
                    .filter(|n| is(n, CHANGES))
                    .cloned()
                    .collect(),
            };
            serde_json::to_writer(&mut encoder, &note)
                .map_err(|error| Error::Storage(error.to_string()))?;
            let name = new_name(FOLDED);
            put_new(folder, &name, encoder.finish()?).await?;
            new.files.insert(name, 0);
        }
        for name in old.files.keys() {
            folder.discard(&format!("{FOLDER}{name}")).await?;
        }
        Ok::<_, Error>(())
    }
    .await;
    if let Err(error) = result {
        eprintln!("[developer] Cannot clear the folded sync files: {error}");
    }
}

/// What this device merged from the folder at `place`, if it still knows.
pub(super) async fn folder_state(db: &Database, place: &str) -> Result<Option<FolderState>> {
    let place = place.to_owned();
    let row: Option<(String, String)> = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT etag, files FROM sync_folder_state WHERE place = ?1",
                [place],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
        .await?;
    row.map(|(etag, files)| {
        let files = serde_json::from_str(&files)
            .map_err(|e| Error::Storage(format!("invalid sync folder state: {e}")))?;
        Ok(FolderState {
            etag: Some(etag),
            files,
        })
    })
    .transpose()
}

/// Remembers `state`; without a version there is nothing to compare the folder with, so the
/// next cycle reads it whole. `sent` says the folder now holds every record of this device.
pub(super) async fn save_folder_state(
    db: &Database,
    place: &str,
    state: &FolderState,
    sent: bool,
) -> Result<()> {
    let place = place.to_owned();
    let etag = state.etag.clone();
    let files = serde_json::to_string(&state.files).expect("names and sizes serialize");
    write_call(db, move |c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM sync_folder_state", [])?;
        if let Some(etag) = etag {
            tx.execute(
                "INSERT INTO sync_folder_state (place, etag, files) VALUES (?1, ?2, ?3)",
                params![place, etag, files],
            )?;
        }
        if sent {
            tx.execute("DELETE FROM sync_unsent", [])?;
        }
        tx.commit()?;
        Ok(())
    })
    .await
}

pub(super) async fn forget_folder_state(db: &Database) -> Result<()> {
    write_call(db, |c| {
        c.execute("DELETE FROM sync_folder_state", [])?;
        Ok(())
    })
    .await
}
