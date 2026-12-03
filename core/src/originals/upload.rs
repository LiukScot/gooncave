//! Uploading originals and thumbnails, and fetching missing thumbnails.

use super::*;

/// Local thumbnails are named from the first 12 hex digits of the hash; the folder uses the
/// whole hash, so a listing finds them. Returns the rule's suffix (`.jpg`, `-crop.jpg`, ...).
pub(super) fn thumbnail_suffix(name: &str, prefix: usize) -> Option<&str> {
    let suffix = name.get(prefix..)?;
    [
        ".jpg",
        media::CROPPED_THUMB_SUFFIX,
        media::LEGACY_ANIMATED_THUMB_SUFFIX,
        media::MOTION_POSTER_SUFFIX,
        media::MIDDLE_THUMB_SUFFIX,
        media::PICKED_THUMB_SUFFIX,
    ]
    .contains(&suffix)
    .then_some(suffix)
}

/// Whether thumbnail `newer` should take the place of `older`: there is none yet, or `newer` comes
/// from a newer video frame rule. Never the other way, so a device that has not made its video
/// thumbnails again cannot bring back a black one.
pub(super) fn replaces_thumbnail(newer: &str, older: Option<&String>) -> bool {
    older.is_none_or(|older| {
        media::video_thumbnail_rule(newer) > media::video_thumbnail_rule(older)
            // Only a GIF gets a motion poster, and a still one never animates its tile.
            || (newer.ends_with(media::MOTION_POSTER_SUFFIX)
                && !older.ends_with(media::MOTION_POSTER_SUFFIX)
                && media::video_thumbnail_rule(older) == 0)
    })
}

pub(super) fn extension(path: &str) -> Option<String> {
    let extension = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    media::detect_kind(Path::new(&format!("file.{extension}"))).map(|_| extension)
}

/// Uploads every original and thumbnail of this device that the folder lacks.
pub(super) async fn upload(db: &Database, folder: &Folder, listing: &Listing) -> Result<()> {
    let rows: Vec<(String, String, String, Option<String>)> = db
        .call(|c| {
            let mut s = c.prepare(
                "SELECT f.sha256, f.path, folders.path, f.thumb_path FROM files f
                 JOIN library_folders folders ON folders.id = f.folder_id
                 WHERE f.location_type = 'LOCAL' AND f.sha256 NOT IN (SELECT sha256 FROM trash) GROUP BY f.sha256",
            )?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let missing: Vec<_> = rows
        .into_iter()
        .filter(|(sha, _, _, thumb)| {
            !listing.media.contains_key(sha)
                || thumb
                    .as_deref()
                    .is_some_and(|thumb| replaces_thumbnail(thumb, listing.thumbs.get(sha)))
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    folder.create_folder(MEDIA).await?;
    folder.create_folder(THUMBS).await?;
    let total = missing.len();
    for (done, (sha, path, root, thumb)) in missing.into_iter().enumerate() {
        db.originals
            .set_status(json!({"state": "uploading", "done": done, "total": total, "error": null}));
        // A file whose original stays out of the folder keeps its thumbnail out too.
        if !listing.media.contains_key(&sha)
            && !upload_original(db, folder, &sha, &path, &root).await?
        {
            continue;
        }
        if let Some(thumb) = thumb {
            upload_thumbnail(db, folder, listing, &sha, &thumb).await?;
        }
    }
    forget_listing(db);
    Ok(())
}

/// Copies the original of `sha`, stored at `path` under the library folder `root`, into the folder.
/// Returns `false` when the file has no extension or is no longer on this device.
pub(super) async fn upload_original(
    db: &Database,
    folder: &Folder,
    sha: &str,
    path: &str,
    root: &str,
) -> Result<bool> {
    let Some(extension) = extension(path) else {
        return Ok(false);
    };
    let local = db
        .library()
        .resolve_file(Path::new(root), Path::new(path))?;
    // A file deleted outside GoonCave since the last scan must not stop every other upload.
    if !tokio::fs::try_exists(&local).await? {
        eprintln!(
            "Skipped uploading {}: the file is no longer on this device. The next folder scan removes it.",
            &sha[..12]
        );
        return Ok(false);
    }
    folder
        .put_file(&format!("{MEDIA}{sha}.{extension}"), &local)
        .await?;
    let stored = sha.to_owned();
    db.call(move |c| {
        c.execute(
            "INSERT OR IGNORE INTO sync_folder_originals (sha256) VALUES (?1)",
            [stored],
        )?;
        Ok(true)
    })
    .await
}

/// Copies the local thumbnail `thumb` of `sha` into the folder when it is better than the one
/// the folder holds, and deletes that older one.
pub(super) async fn upload_thumbnail(
    db: &Database,
    folder: &Folder,
    listing: &Listing,
    sha: &str,
    thumb: &str,
) -> Result<()> {
    let older = listing.thumbs.get(sha);
    let Some(name) = Path::new(thumb)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| replaces_thumbnail(name, older))
    else {
        return Ok(());
    };
    let local = db.library().thumbnails.join(name);
    let Some(suffix) = thumbnail_suffix(name, 12) else {
        return Ok(());
    };
    if !tokio::fs::try_exists(&local).await? {
        return Ok(());
    }
    let stored = format!("{sha}{suffix}");
    folder
        .put_file(&format!("{THUMBS}{stored}"), &local)
        .await?;
    if let Some(older) = older.filter(|older| **older != stored) {
        folder.delete(&format!("{THUMBS}{older}")).await?;
    }
    Ok(())
}

/// Gives files missing on this device the thumbnail another device stored in the folder, or a
/// better one than they have (see `replaces_thumbnail`).
pub(super) async fn fetch_thumbnails(
    db: &Database,
    folder: &Folder,
    listing: &Listing,
) -> Result<()> {
    let wanted: Vec<(String, Option<String>)> = db
        .call(|c| {
            let mut s = c.prepare(
                "SELECT DISTINCT sha256, thumb_path FROM files WHERE location_type = 'REMOTE'",
            )?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let directory = db.library().thumbnails.clone();
    tokio::fs::create_dir_all(&directory).await?;
    for (sha, previous) in wanted {
        let Some(name) = listing
            .thumbs
            .get(&sha)
            .filter(|name| replaces_thumbnail(name, previous.as_ref()))
        else {
            continue;
        };
        let Some(suffix) = thumbnail_suffix(name, 64) else {
            continue;
        };
        let target = directory.join(format!("{}{suffix}", &sha[..12]));
        if !tokio::fs::try_exists(&target).await? {
            let part = tempfile::Builder::new()
                .prefix(".thumbnail-")
                .tempfile_in(&directory)?;
            if folder
                .download(&format!("{THUMBS}{name}"), part.path(), MAX_THUMBNAIL_BYTES)
                .await?
                .is_none()
            {
                continue;
            }
            part.persist(&target).map_err(|e| Error::Io(e.error))?;
        }
        let stored = target.to_string_lossy().into_owned();
        let orphan = db
            .call(move |c| {
                c.execute(
                    &format!("UPDATE files SET thumb_path = ?1, updated_at = {NOW} WHERE sha256 = ?2 AND location_type = 'REMOTE'"),
                    params![stored, sha],
                )?;
                Ok(match previous {
                    Some(previous) if !library::thumb_in_use(c, &previous)? => vec![previous],
                    _ => Vec::new(),
                })
            })
            .await?;
        library::remove_thumbnails(&directory, orphan).await;
    }
    Ok(())
}
