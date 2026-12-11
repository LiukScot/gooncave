//! Importing, hashing and recording files, and forgetting removed ones with their thumbnails.

use super::*;

/// Imports one file into `folder`. An unchanged file is skipped unless it still needs a
/// thumbnail and was not tried in this run; its stored hash is reused. Returns whether the
/// gallery must reload: the file is new, or its content or thumbnail changed.
pub(crate) async fn import(
    database: &Database,
    folder: &str,
    path: &Path,
    known: Option<&Known>,
) -> Result<bool> {
    let metadata = tokio::fs::metadata(path).await?;
    let size =
        i64::try_from(metadata.len()).map_err(|_| Error::Storage("file too large".into()))?;
    let mtime = iso_millis(metadata.modified()?);
    // Every processing attempt is recorded, so an unchanged file is tried at most once per run.
    let first_attempt = THUMBNAIL_RETRIED
        .lock()
        .map_err(|_| Error::Storage("scan state lock poisoned".into()))?
        .insert((path.to_string_lossy().into_owned(), size, mtime.clone()));
    let mut sha256 = None;
    if let Some(known) = known.filter(|known| known.size == size && known.mtime == mtime) {
        if !first_attempt || !needs_thumbnail(known, path) {
            return Ok(false);
        }
        sha256 = Some(known.sha256.clone());
    }
    let scanned = process(database, path, size, mtime, sha256).await?;
    // A replaced thumbnail is deleted below, so a gallery still showing it must reload.
    let changed = known.is_none_or(|known| {
        known.sha256 != scanned.sha256 || (scanned.thumb.is_some() && scanned.thumb != known.thumb)
    });
    let folder = folder.to_owned();
    let previous = known.and_then(|known| known.thumb.clone());
    let replaced = database
        .call(move |connection| {
            let tx = connection.transaction()?;
            upsert(&tx, &folder, &scanned)?;
            tx.commit()?;
            Ok(match previous {
                Some(previous) if !thumb_in_use(connection, &previous)? => vec![previous],
                _ => Vec::new(),
            })
        })
        .await?;
    remove_thumbnails(&database.library().thumbnails, replaced).await;
    Ok(changed)
}

pub(crate) async fn process(
    database: &Database,
    path: &Path,
    size: i64,
    mtime: String,
    sha256: Option<String>,
) -> Result<Scanned> {
    let path = database
        .library()
        .resolve_file(&database.library().root, path)?;
    let kind =
        media::detect_kind(&path).ok_or_else(|| Error::Invalid("Unsupported file type".into()))?;
    let sha256 = match sha256 {
        Some(sha256) => sha256,
        None => {
            let hashed = path.to_owned();
            tokio::task::spawn_blocking(move || sha256_of(&hashed))
                .await
                .map_err(|error| Error::Storage(error.to_string()))??
        }
    };
    // An original coming back to this device kept its size, hash and thumbnail, so a person
    // waiting to see it does not wait for the picture to be decoded three more times.
    let returning = remote_copy(database, sha256.clone()).await?;
    if let Some((stored, phash)) = &returning {
        if let Some(thumb) = stored.thumb.as_ref().filter(|thumb| {
            Path::new(thumb).is_file()
                && stored.width.is_some()
                && stored.height.is_some()
                && (kind != MediaKind::Video || stored.duration_ms.is_some())
                && (kind == MediaKind::Video || phash.is_some())
                && !needs_thumbnail(stored, &path)
        }) {
            return Ok(Scanned {
                path: path.to_string_lossy().into_owned(),
                size,
                mtime,
                sha256,
                phash: phash.clone(),
                kind,
                probe: media::Probe {
                    width: stored.width,
                    height: stored.height,
                    duration_ms: stored.duration_ms,
                    ..media::Probe::default()
                },
                thumb: Some(thumb.clone()),
            });
        }
    }
    let mut probe = media::probe(&path, kind).await.unwrap_or_else(|error| {
        eprintln!("Cannot read size of {}: {error}", path.display());
        media::Probe::default()
    });
    // A GIF's length is for comparing copies; the Library shows a length on videos only.
    if kind == MediaKind::Image {
        probe.duration_ms = None;
    }
    let phash = match kind {
        MediaKind::Image => media::average_hash(&path)
            .await
            .map_err(|error| eprintln!("Cannot hash {}: {error}", path.display()))
            .ok(),
        MediaKind::Video => None,
    };
    // A returning original's tile makes the video when it needs it.
    let thumb = media::thumbnail(
        &path,
        kind,
        probe,
        &database.library().thumbnails,
        &sha256[..12],
        returning.is_none(),
    )
    .await
    .map_err(|error| eprintln!("Cannot make thumbnail of {}: {error}", path.display()))
    .ok()
    .map(|thumb| thumb.to_string_lossy().into_owned());
    Ok(Scanned {
        path: path.to_string_lossy().into_owned(),
        size,
        mtime,
        sha256,
        phash,
        kind,
        probe,
        thumb,
    })
}

/// The `REMOTE` row of the original with `sha256`, with its similarity hash: what a copy that
/// comes back to this device can keep.
async fn remote_copy(
    database: &Database,
    sha256: String,
) -> Result<Option<(Known, Option<String>)>> {
    database
        .call(move |c| {
            Ok(c.query_row(
                "SELECT id, size_bytes, mtime, thumb_path, width, height, duration_ms, phash
                 FROM files WHERE sha256 = ?1 AND location_type = 'REMOTE' ORDER BY created_at LIMIT 1",
                [&sha256],
                |r| {
                    Ok((
                        Known {
                            id: r.get(0)?,
                            size: r.get(1)?,
                            mtime: r.get(2)?,
                            sha256: sha256.clone(),
                            thumb: r.get(3)?,
                            width: r.get(4)?,
                            height: r.get(5)?,
                            duration_ms: r.get(6)?,
                        },
                        r.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()?)
        })
        .await
}

pub(crate) fn sha256_of(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Inserts or updates the row for `scanned.path`; returns the file id.
pub(crate) fn upsert(
    connection: &rusqlite::Transaction<'_>,
    folder: &str,
    scanned: &Scanned,
) -> Result<String> {
    let existing: Option<String> = connection
        .query_row(
            "SELECT id FROM files WHERE folder_id = ?1 AND path = ?2",
            params![folder, scanned.path],
            |row| row.get(0),
        )
        .optional()?;
    let existing = match existing {
        Some(id) => Some(id),
        None => crate::originals::claim_remote(connection, &scanned.sha256, folder, &scanned.path)?,
    };
    if existing.is_none() {
        // A new copy of a deleted file brings it back: without this, the purge would delete
        // it again and remove its booru favorite.
        connection.execute("DELETE FROM trash WHERE sha256 = ?1", [&scanned.sha256])?;
    }
    let id = existing
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let values = params![
        id,
        folder,
        scanned.path,
        scanned.size,
        scanned.mtime,
        scanned.sha256,
        scanned.phash,
        scanned.kind.as_str(),
        scanned.probe.width,
        scanned.probe.height,
        scanned.probe.duration_ms,
        scanned.thumb
    ];
    if existing.is_some() {
        // Keep the previous hash or thumbnail when this pass could not make one.
        connection.execute(
            &format!(
                "UPDATE files SET size_bytes = ?4, mtime = ?5, sha256 = ?6, phash = COALESCE(?7, phash),
                   media_type = ?8, width = ?9, height = ?10, duration_ms = ?11,
                   thumb_path = COALESCE(?12, thumb_path), updated_at = {NOW}
                 WHERE id = ?1 AND folder_id = ?2 AND path = ?3"
            ),
            values,
        )?;
    } else {
        connection.execute(
            &format!(
                "INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, phash, media_type, width, height, duration_ms, thumb_path, created_at, updated_at)
                 VALUES (?1, ?2, 'LOCAL', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, {NOW}, {NOW})"
            ),
            values,
        )?;
    }
    Ok(id)
}

/// Gives the copies of `sha` the date of their earliest favorite when it is older than their
/// Library date: a favorite downloaded months after it was made would otherwise land on top of
/// the Library. Content added again on purpose (`raised_at`) keeps that date. Only a date in
/// the Library's own form counts: another one would sort wrongly and fail to sync.
pub(crate) fn date_from_favorites(connection: &Connection, sha: &str) -> Result<()> {
    connection.execute(
        "WITH favorite AS (
           SELECT MIN(fav.created_at) AS at FROM favorite_items fav
           JOIN files f ON f.path = fav.file_path
           WHERE f.sha256 = ?1 AND fav.created_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9].[0-9][0-9][0-9]Z'
         )
         UPDATE files SET gallery_at = (SELECT at FROM favorite)
         WHERE sha256 = ?1 AND gallery_at > (SELECT at FROM favorite)
           AND NOT EXISTS (SELECT 1 FROM files r WHERE r.sha256 = ?1 AND r.raised_at IS NOT NULL)",
        [sha],
    )?;
    Ok(())
}

/// Forgets the rows of files the scan did not find, given as `(id, path)` from its start. A row
/// the clean-up freed meanwhile names the synced copy now, not the missing file, and stays:
/// deleting it made sync add the file again as a new row, and the Gallery showed both.
pub(super) fn forget_vanished(
    connection: &Connection,
    removed: Vec<(String, String)>,
) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for (id, path) in removed {
        let unchanged: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE id = ?1 AND path = ?2 AND location_type = 'LOCAL')",
            params![id, path],
            |row| row.get(0),
        )?;
        if unchanged {
            ids.push(id);
        }
    }
    forget_files(connection, &ids)
}

/// Deletes file rows and their read marks; returns thumbnails no remaining row uses.
pub(crate) fn forget_files(connection: &Connection, ids: &[String]) -> Result<Vec<String>> {
    let mut orphans = Vec::new();
    for id in ids {
        let thumb: Option<String> = connection
            .query_row("SELECT thumb_path FROM files WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .flatten();
        connection.execute("DELETE FROM files WHERE id = ?1", [id])?;
        // read_marks has no foreign key: the same table holds remote posts.
        connection.execute(
            "DELETE FROM read_marks WHERE scope IN ('file', 'opened') AND item_key = ?1",
            [id],
        )?;
        if let Some(thumb) = thumb {
            if !thumb_in_use(connection, &thumb)? {
                orphans.push(thumb);
            }
        }
    }
    Ok(orphans)
}

// Byte-identical copies share one thumbnail, named from the content hash.
pub(crate) fn thumb_in_use(connection: &Connection, thumb: &str) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM files WHERE thumb_path = ?1)",
        [thumb],
        |row| row.get(0),
    )?)
}

/// Removes thumbnails by name from `directory` only: a stored path never reaches other files.
pub(crate) async fn remove_thumbnails(directory: &Path, paths: Vec<String>) {
    for stored in paths {
        let Some(name) = Path::new(&stored).file_name() else {
            continue;
        };
        let motion = name.to_str().and_then(media::cached_motion_name);
        for path in
            std::iter::once(directory.join(name)).chain(motion.map(|name| directory.join(name)))
        {
            if let Err(error) = tokio::fs::remove_file(&path).await {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("Cannot remove thumbnail {}: {error}", path.display());
                }
            }
        }
    }
}
