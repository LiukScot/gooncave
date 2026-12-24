//! Fetching originals this device lacks from the folder.

use super::*;

/// How long opening a favorite waits for the sync folder to say whether it has the original
/// before asking the favorite's site.
pub(super) const FOLDER_ANSWER: Duration = Duration::from_secs(5);

/// Brings the original of a file missing on this device: from the sync folder, otherwise from
/// one of its booru favorites. Returns once the file's row is `LOCAL`.
pub(crate) async fn fetch(db: &Database, id: &str) -> Result<()> {
    let lookup = id.to_owned();
    let row = move |c: &mut Connection| -> Result<Option<(String, i64, String, String)>> {
        Ok(c.query_row(
            "SELECT sha256, size_bytes, location_type, path FROM files WHERE id = ?1",
            [&lookup],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?)
    };
    let Some((sha, ..)) = db.call(row.clone()).await? else {
        return Err(Error::Invalid("File not found.".into()));
    };
    exclusive(db, &sha, fetch_locked(db, row)).await
}

/// Runs `work` while nothing else fetches or installs the file with `sha`.
pub(super) async fn exclusive<T>(
    db: &Database,
    sha: &str,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    let lock = db
        .originals
        .fetching
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(sha.to_owned())
        .or_default()
        .clone();
    let fetching = lock.lock().await;
    let result = work.await;
    drop(fetching);
    let mut map = db
        .originals
        .fetching
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    // The map and this call hold the only references: nobody else waits on this file.
    if Arc::strong_count(&lock) == 2 {
        map.remove(sha);
    }
    result
}

pub(super) async fn fetch_locked(
    db: &Database,
    row: impl Fn(&mut Connection) -> Result<Option<(String, i64, String, String)>>
        + Clone
        + Send
        + 'static,
) -> Result<()> {
    let Some((sha, size, location, path)) = db.call(row.clone()).await? else {
        return Err(Error::Invalid("File not found.".into()));
    };
    if location == "LOCAL" {
        return Ok(());
    }
    let mut folder_error = None;
    let mut unanswered = None;
    if let Some(folder) = sync::connected_folder(db).await? {
        // The folder may have the original even when the sites cannot be read; reading them
        // again below reports why.
        let favorite = favorite_posts(db, path.clone())
            .await
            .is_ok_and(|posts| !posts.is_empty());
        match from_folder(db, &folder, &sha, size, favorite.then_some(FOLDER_ANSWER)).await {
            Ok(Some(true)) => return Ok(()),
            Ok(Some(false)) => {}
            Ok(None) => unanswered = Some(folder),
            Err(error) => folder_error = Some(error),
        }
    }
    // Also waits out a sync pass, which links synced files to their favorites.
    let posts = {
        let _writes = db.favorites.writes.lock().await;
        favorite_posts(db, path).await?
    };
    let ranked = sha.clone();
    let posts = db
        .call(move |c| {
            crate::best_quality::own_copy_first(c, &ranked, posts, |(site, id)| {
                (booru_favorites::provider(site), id.clone())
            })
        })
        .await?;
    for (site, remote_id) in posts {
        let provider = booru_favorites::provider(&site);
        // Downloaded without the lock, so other favorite changes do not wait for it.
        let download =
            favorite_library::fetch(db, &Transport::default(), &site, &remote_id, None).await;
        let _writes = db.favorites.writes.lock().await;
        let Some((.., location, path)) = db.call(row.clone()).await? else {
            return Err(Error::Invalid("File not found.".into()));
        };
        if location == "LOCAL" {
            return Ok(());
        }
        let saved = match download {
            Ok(_) if !is_favorite(db, path, &provider, &remote_id).await? => continue,
            Ok(download) => favorite_library::save(db, &site, &remote_id, download, true).await,
            Err(error) => Err(error),
        };
        match saved {
            Ok(_) => {
                if db
                    .call(row.clone())
                    .await?
                    .is_none_or(|(.., location, _)| location == "LOCAL")
                {
                    return Ok(());
                }
            }
            Err(error) => eprintln!("Cannot fetch {sha} from {provider}: {error}"),
        }
    }
    if let Some(folder) = unanswered {
        match from_folder(db, &folder, &sha, size, None).await {
            Ok(Some(true)) => return Ok(()),
            Ok(_) => {}
            Err(error) => folder_error = Some(error),
        }
    }
    Err(folder_error.unwrap_or_else(|| {
        Error::Remote("This file is not on this device, and neither the sync folder nor a booru favorite has its original. Open GoonCave on a device that has it and turn on Sync pictures and videos in Backup & sync.".into())
    }))
}

/// The booru favorites of the file at `path`, with the site each belongs to. A favorite whose
/// site was removed is left out.
pub(super) async fn favorite_posts(
    db: &Database,
    path: String,
) -> Result<Vec<(boorus::Site, String)>> {
    let favorites: Vec<(String, String)> = db
        .call(move |c| {
            let mut s = c.prepare(
                "SELECT provider, remote_id FROM favorite_items WHERE user_id = ?1 AND file_path = ?2",
            )?;
            let rows = s
                .query_map(params![OWNER_ID, path], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    if favorites.is_empty() {
        return Ok(Vec::new());
    }
    let sites = boorus::sites(db).await?;
    Ok(favorites
        .into_iter()
        .filter_map(|(provider, remote_id)| {
            let site = sites
                .iter()
                .find(|s| booru_favorites::provider(s) == provider)?;
            Some((site.clone(), remote_id))
        })
        .collect())
}

/// Whether the file at `path` is still the favorite `remote_id` of `provider`: the person may
/// have removed it while its file downloaded.
pub(super) async fn is_favorite(
    db: &Database,
    path: String,
    provider: &str,
    remote_id: &str,
) -> Result<bool> {
    Ok(favorite_posts(db, path)
        .await?
        .iter()
        .any(|(site, id)| booru_favorites::provider(site) == provider && id == remote_id))
}

/// The name and extension of the original in the folder, or `None` when the folder does not hold it.
pub(super) async fn listed_original(
    db: &Database,
    folder: &Folder,
    sha: &str,
) -> Result<Option<(String, String)>> {
    let mut listing = listing(db, folder, false).await?;
    if !listing.media.contains_key(sha) {
        listing = self::listing(db, folder, true).await?;
    }
    let Some(name) = listing.media.get(sha).cloned() else {
        return Ok(None);
    };
    Ok(extension(&name).map(|extension| (name, extension)))
}

/// Downloads the original from the folder into `Synced` and imports it. Returns `false` when
/// the folder does not hold it, and `None` when the folder has not said so within `answer`.
/// The download itself has no such limit, so a large original is never cut.
pub(super) async fn from_folder(
    db: &Database,
    folder: &Folder,
    sha: &str,
    size: i64,
    answer: Option<Duration>,
) -> Result<Option<bool>> {
    let listed = listed_original(db, folder, sha);
    let listed = match answer {
        Some(limit) => match tokio::time::timeout(limit, listed).await {
            Ok(listed) => listed?,
            Err(_) => {
                eprintln!("[developer] The sync folder has not said within {} s whether it has an original, so the favorite's site is asked", limit.as_secs());
                return Ok(None);
            }
        },
        None => listed.await?,
    };
    let Some((name, extension)) = listed else {
        return Ok(Some(false));
    };
    let (folder_id, directory) = db.call(|c| synced_folder(c)).await?;
    let part = tempfile::Builder::new()
        .prefix(".original-")
        .tempfile_in(&directory)?;
    let limit = u64::try_from(size).unwrap_or(0);
    let Some(got) = folder
        .download(&format!("{MEDIA}{name}"), part.path(), limit)
        .await?
    else {
        // Another device removed it after the folder was listed.
        db.originals.forget_listing();
        return Ok(Some(false));
    };
    install_from_folder(
        db,
        &folder_id,
        &directory,
        sha,
        &extension,
        part.path(),
        &got,
    )
    .await?;
    Ok(Some(true))
}

/// Adds the original downloaded to `part` to the library if its SHA-256, `got`, is `sha`.
pub(super) async fn install_from_folder(
    db: &Database,
    folder_id: &str,
    directory: &Path,
    sha: &str,
    extension: &str,
    part: &Path,
    got: &str,
) -> Result<()> {
    if got != sha {
        return Err(Error::Remote(
            "The copy of this file in the sync folder is damaged. Open GoonCave on the device that has it to upload it again.".into(),
        ));
    }
    let target = directory.join(format!("{sha}.{extension}"));
    tokio::fs::rename(part, &target).await?;
    library::import(db, folder_id, &target, None).await?;
    Ok(())
}
