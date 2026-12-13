//! Scanning library folders: which folders, which media paths and which files need thumbnails.

use super::*;

/// The root folder and each of its direct subfolders, as stored rows `(id, path)`.
pub(super) async fn sync_folders(database: &Database) -> Result<Vec<(String, PathBuf)>> {
    let root = database.library().root.clone();
    database.library().resolve_folder(&root)?;
    let mut children = Vec::new();
    for entry in std::fs::read_dir(&root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            children.push(entry.path());
        }
    }
    let (folders, orphans) = database
        .call(move |connection| {
            let transaction = connection.transaction()?;
            let mut managed = vec![root.clone()];
            managed.extend(children);
            let mut folders = Vec::new();
            for path in &managed {
                let path_text = path.to_string_lossy().into_owned();
                let existing: Option<String> = transaction
                    .query_row(
                        "SELECT id FROM folders WHERE user_id = ?1 AND path = ?2",
                        params![OWNER_ID, path_text],
                        |row| row.get(0),
                    )
                    .optional()?;
                let id = match existing {
                    Some(id) => id,
                    None => {
                        let id = uuid::Uuid::new_v4().to_string();
                        transaction.execute(
                            &format!("INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES (?1, ?2, ?3, 'LOCAL', {NOW}, {NOW}, 'IDLE')"),
                            params![id, OWNER_ID, path_text],
                        )?;
                        id
                    }
                };
                // Write only what changes: the sync counts a write here as new files to export.
                transaction.execute(
                    "INSERT OR IGNORE INTO active_library_folders (id) VALUES (?1)",
                    [&id],
                )?;
                folders.push((id, path.clone()));
            }
            let inactive: Vec<String> = {
                let mut statement = transaction.prepare("SELECT id FROM active_library_folders")?;
                let ids = statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                ids.into_iter()
                    .filter(|id| !folders.iter().any(|(active, _)| active == id))
                    .collect()
            };
            for id in inactive {
                transaction.execute("DELETE FROM active_library_folders WHERE id = ?1", [&id])?;
            }
            // A subfolder removed or renamed on disk takes its rows with it.
            let stale: Vec<String> = {
                let mut statement =
                    transaction.prepare("SELECT id, path FROM folders WHERE user_id = ?1")?;
                let rows = statement.query_map([OWNER_ID], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut stale = Vec::new();
                for row in rows {
                    let (id, path) = row?;
                    let path = PathBuf::from(path);
                    if path.parent() == Some(root.as_path()) && !managed.contains(&path) {
                        stale.push(id);
                    }
                }
                stale
            };
            let mut orphans = Vec::new();
            for folder in stale {
                let ids: Vec<String> = {
                    let mut statement =
                        transaction.prepare("SELECT id FROM files WHERE folder_id = ?1")?;
                    let ids = statement
                        .query_map([&folder], |row| row.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    ids
                };
                orphans.extend(forget_files(&transaction, &ids)?);
                transaction.execute("DELETE FROM folders WHERE id = ?1", [&folder])?;
            }
            transaction.commit()?;
            Ok((folders, orphans))
        })
        .await?;
    remove_thumbnails(&database.library().thumbnails, orphans).await;
    Ok(folders)
}

/// Scans every managed folder: imports new and changed files, drops rows of removed ones.
pub async fn scan(database: &Database) -> Result<()> {
    let _scanning = database.scan.lock.read().await;
    database.scan.running.store(true, Ordering::Relaxed);
    let result = scan_all(database).await;
    database.scan.running.store(false, Ordering::Relaxed);
    result
}

pub(super) async fn scan_all(database: &Database) -> Result<()> {
    let root = database.library().root.clone();
    let folders = sync_folders(database).await?;
    database
        .scan
        .found
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .retain(|id, _| folders.iter().any(|(folder, _)| folder == id));
    let subfolders: HashSet<PathBuf> = folders
        .iter()
        .map(|(_, path)| path.clone())
        .filter(|path| path != &root)
        .collect();
    let mut changed = false;
    for (folder, path) in folders {
        let result = scan_folder(database, &folder, &path, &subfolders).await;
        // A folder that failed partway may have imported or removed files before the error.
        let folder_changed = !matches!(result, Ok(false));
        changed |= folder_changed;
        let id = folder.clone();
        // The gallery reloads when `last_scan_at` moves, so a scan that found nothing leaves it.
        database
            .call(move |connection| {
                connection.execute(
                    &format!("UPDATE folders SET last_scan_at = {NOW}, updated_at = {NOW} WHERE id = ?1 AND (?2 OR last_scan_at IS NULL)"),
                    rusqlite::params![id, folder_changed],
                )?;
                Ok(())
            })
            .await?;
        if let Err(error) = result {
            eprintln!("Scan of {} failed: {error}", path.display());
        }
    }
    if changed {
        crate::duplicate_policy::notify(database, "local-library-changed").await;
    }
    Ok(())
}

pub(super) fn media_paths(
    directory: &Path,
    skip: &HashSet<PathBuf>,
    found: &mut Vec<PathBuf>,
) -> Result<()> {
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        // Symbolic links are skipped: they could lead outside the library folder.
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if !skip.contains(&path) {
                media_paths(&path, skip, found)?;
            }
        } else if !file_type.is_file() {
            continue;
        } else if entry
            .file_name()
            .to_string_lossy()
            .starts_with(crate::favorite_library::PART_PREFIX)
        {
            // A favorite still downloading joins the library when it is saved; one a stopped
            // download left behind can be gigabytes, so it goes.
            let name = entry.file_name();
            if entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|modified| {
                    crate::favorite_library::abandoned_part(&name.to_string_lossy(), modified)
                })
            {
                if let Err(error) = std::fs::remove_file(&path) {
                    eprintln!("[developer] Cannot remove a favorite download left behind: {error}");
                }
            }
        } else if media::detect_kind(&path).is_some() {
            found.push(path);
        }
    }
    Ok(())
}

pub(super) async fn scan_folder(
    database: &Database,
    folder: &str,
    directory: &Path,
    subfolders: &HashSet<PathBuf>,
) -> Result<bool> {
    database.library().resolve_folder(directory)?;
    let id = folder.to_owned();
    let known: HashMap<String, Known> = database
        .call(move |connection| {
            let mut statement = connection.prepare(
                "SELECT id, path, size_bytes, mtime, thumb_path, width, height, sha256, duration_ms FROM files WHERE folder_id = ?1 AND location_type = 'LOCAL'",
            )?;
            let rows = statement.query_map([&id], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    Known {
                        id: row.get(0)?,
                        size: row.get(2)?,
                        mtime: row.get(3)?,
                        thumb: row.get(4)?,
                        width: row.get(5)?,
                        height: row.get(6)?,
                        sha256: row.get(7)?,
                        duration_ms: row.get(8)?,
                    },
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await?;
    let directory = directory.to_owned();
    let skip = subfolders.clone();
    let paths = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        media_paths(&directory, &skip, &mut found).map(|()| found)
    })
    .await
    .map_err(|error| Error::Storage(error.to_string()))??;
    database
        .scan
        .found
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(folder.to_owned(), paths.len() as u64);
    let mut seen = HashSet::new();
    let mut changed = false;
    for path in paths {
        let path_text = path.to_string_lossy().into_owned();
        seen.insert(path_text.clone());
        match import(database, folder, &path, known.get(&path_text)).await {
            Ok(imported) => changed |= imported,
            Err(error) => eprintln!("Cannot import {}: {error}", path.display()),
        }
    }
    let removed: Vec<(String, String)> = known
        .into_iter()
        .filter(|(path, _)| !seen.contains(path))
        .map(|(path, known)| (known.id, path))
        .collect();
    if !removed.is_empty() {
        let orphans = database
            .call(move |connection| {
                let transaction = connection.transaction()?;
                let orphans = forget_vanished(&transaction, removed)?;
                transaction.commit()?;
                Ok(orphans)
            })
            .await?;
        remove_thumbnails(&database.library().thumbnails, orphans).await;
        changed = true;
    }
    Ok(changed)
}

/// Whether an unchanged file still needs its thumbnail: none was made, or another rule made it.
pub(super) fn needs_thumbnail(known: &Known, path: &Path) -> bool {
    match &known.thumb {
        None => true,
        Some(thumb) if media::is_gif(path) => {
            !thumb.ends_with(media::MOTION_POSTER_SUFFIX)
                || media::motion_thumbnail_name(thumb)
                    .is_some_and(|name| !Path::new(&name).is_file())
        }
        Some(thumb)
            if media::detect_kind(path)
                .and_then(|kind| media::thumbnail_seek(kind, known.duration_ms))
                .is_some() =>
        {
            !thumb.ends_with(media::PICKED_THUMB_SUFFIX)
        }
        Some(thumb) => {
            media::is_strip(known.width, known.height)
                && !thumb.ends_with(media::CROPPED_THUMB_SUFFIX)
        }
    }
}
