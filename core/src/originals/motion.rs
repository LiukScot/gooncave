//! Animated tiles made from the GIF originals this device has or can fetch.

use super::*;

/// Each GIF is downloaded whole and decoded frame by frame; as many at once as Explore.
pub(super) static REMOTE_MOTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// Larger GIFs keep a still tile rather than spend that much traffic on a thumbnail.
pub(super) const MAX_MOTION_SOURCE_BYTES: i64 = 25 << 20;

/// Makes an animated tile from the original of a GIF on this device, or from a temporary copy
/// of a remote one. Each device encodes the video in a format its own player reads. Returns
/// whether `video` exists afterwards; failures are already in the log.
pub(crate) async fn remote_motion(db: &Database, poster: &Path, video: &Path) -> Result<bool> {
    // A tile that leaves the screen cancels its request and drops this future, so the slots go
    // to the tiles still in view.
    let made = make_remote_motion(db, poster, video, &Transport::default()).await;
    if let Err(error) = &made {
        eprintln!("Cannot make the animated tile of a GIF: {error}");
    }
    made
}

pub(super) async fn make_remote_motion(
    db: &Database,
    poster: &Path,
    video: &Path,
    transport: &Transport,
) -> Result<bool> {
    let skipped = |reason: &str| {
        eprintln!(
            "[developer] No animated tile for {}: {reason}",
            poster.display()
        );
        Ok(false)
    };
    let stored = poster.to_string_lossy().into_owned();
    let Some((sha, size, width, height, path, local_root)) = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT f.sha256, f.size_bytes, f.width, f.height, f.path,
                   CASE f.location_type WHEN 'LOCAL' THEN lf.path END
                 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                 WHERE f.thumb_path = ?1 ORDER BY f.location_type LIMIT 1",
                [stored],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?)
        })
        .await?
    else {
        return skipped("no file has this preview");
    };
    let local = match local_root {
        Some(root) => Some(
            db.library()
                .resolve_file(Path::new(&root), Path::new(&path))?,
        ),
        None => None,
    };
    if local.as_deref().is_some_and(|path| !media::is_gif(path)) {
        return skipped("the file is not a GIF");
    }
    if local.is_none() && size > MAX_MOTION_SOURCE_BYTES {
        return skipped("the GIF is too large to download for a preview");
    }
    let _slot = REMOTE_MOTION
        .acquire()
        .await
        .map_err(|_| Error::Storage("The animated tile request was cancelled.".into()))?;
    // Another tile of the same GIF may have made it while this one waited.
    if tokio::fs::try_exists(video).await? {
        return Ok(true);
    }
    let temp = db.library().temp.clone();
    tokio::fs::create_dir_all(&temp).await?;
    let work = tempfile::tempdir_in(&temp)?;
    let gif = work.path().join("source.gif");
    let limit = u64::try_from(size).unwrap_or(0);
    let mut downloaded = false;
    let folder = match local {
        Some(_) => None,
        None => sync::connected_folder(db).await?,
    };
    if let Some(folder) = folder {
        match listing(db, &folder, false).await {
            Ok(listing) => {
                if let Some(name) = listing
                    .media
                    .get(&sha)
                    .filter(|name| extension(name) == Some("gif".into()))
                {
                    match folder.download(&format!("{MEDIA}{name}"), &gif, limit).await {
                        Ok(hash) => downloaded = hash.as_deref() == Some(sha.as_str()),
                        Err(error) => eprintln!("[developer] Cannot fetch a GIF preview source from the sync folder: {error}"),
                    }
                }
            }
            Err(error) => {
                eprintln!("[developer] Cannot list the sync folder for a GIF preview: {error}")
            }
        }
    }
    let provider_source;
    let source = if let Some(local) = &local {
        local.as_path()
    } else if downloaded {
        gif.as_path()
    } else {
        let Some(source) = provider_motion_source(db, transport, path, &sha).await? else {
            return skipped("neither the sync folder nor a provider supplied the original GIF");
        };
        provider_source = source;
        provider_source.path()
    };
    let directory = video
        .parent()
        .ok_or_else(|| Error::Storage("Missing thumbnail directory".into()))?;
    let video_name = video
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::Storage("Invalid thumbnail name".into()))?;
    // FFmpeg picks the format from the extension, so the partial name keeps it. A dropped
    // request (the tile left the screen) deletes it.
    let pending = tempfile::Builder::new()
        .prefix(".partial-")
        .suffix(&format!("-{video_name}"))
        .tempfile_in(directory)?
        .into_temp_path();
    media::encode_motion(source, &pending, media::is_strip(width, height)).await?;
    pending.persist(video).map_err(|e| Error::Io(e.error))?;
    Ok(true)
}

pub(super) async fn provider_motion_source(
    db: &Database,
    transport: &Transport,
    path: String,
    sha: &str,
) -> Result<Option<tempfile::NamedTempFile>> {
    let favorites = db
        .call(move |c| {
            let mut stmt = c.prepare(
                "SELECT provider, file_url FROM favorite_items
             WHERE user_id = ?1 AND file_path = ?2 AND file_url IS NOT NULL",
            )?;
            let rows = stmt
                .query_map(params![OWNER_ID, path], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    if favorites.is_empty() {
        return Ok(None);
    }
    let sites = boorus::sites(db).await?;
    for (provider, raw) in favorites {
        let Ok(mut url) = reqwest::Url::parse(&raw) else {
            continue;
        };
        if extension(url.path()).as_deref() != Some("gif") {
            continue;
        }
        let Some(site) = sites
            .iter()
            .find(|site| site.enabled && booru_favorites::provider(site) == provider)
        else {
            continue;
        };
        url.set_fragment(None);
        match crate::gallery_matches::download(transport, site, url.as_str()).await {
            Ok(source) => {
                let path = source.path().to_owned();
                let hash = tokio::task::spawn_blocking(move || library::sha256_of(&path))
                    .await
                    .map_err(|error| Error::Storage(error.to_string()))??;
                if hash == sha {
                    return Ok(Some(source));
                }
                eprintln!("[developer] The provider GIF has changed since it was saved");
            }
            Err(error) => eprintln!(
                "[developer] Cannot fetch a GIF preview source from its provider: {error}"
            ),
        }
    }
    Ok(None)
}
