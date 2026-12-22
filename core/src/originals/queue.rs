//! Background downloads of originals that are on another device or on a booru.

use super::*;

/// How many files wait in the system's background downloads at once.
pub(super) const MAX_OUTSTANDING: usize = 12;
pub(super) const FULL: &str =
    "This device is full. Free some space and GoonCave downloads the rest by itself.";
pub(super) const FOLDER_KEY: &str = "folder:";
pub(super) const FAVORITE_KEY: &str = "favorite:";

/// What a background transfer downloads, from its key.
pub(super) enum Key<'a> {
    Folder {
        sha: &'a str,
    },
    Favorite {
        sha: &'a str,
        provider: &'a str,
        remote_id: &'a str,
    },
}

impl<'a> Key<'a> {
    fn parse(key: &'a str) -> Option<Self> {
        if let Some(sha) = key.strip_prefix(FOLDER_KEY) {
            return Some(Self::Folder { sha });
        }
        let mut parts = key.strip_prefix(FAVORITE_KEY)?.splitn(3, ':');
        Some(Self::Favorite {
            sha: parts.next()?,
            provider: parts.next()?,
            remote_id: parts.next()?,
        })
    }

    fn sha(&self) -> &'a str {
        match self {
            Self::Folder { sha } | Self::Favorite { sha, .. } => sha,
        }
    }
}

pub(super) fn is_full(error: &Error) -> bool {
    matches!(error, Error::Io(error) if error.kind() == std::io::ErrorKind::StorageFull)
}

/// The size and path of a file with `sha` this device lacks.
pub(super) async fn remote_row(db: &Database, sha: &str) -> Result<Option<(i64, String)>> {
    let sha = sha.to_owned();
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT size_bytes, path FROM files WHERE sha256 = ?1 AND location_type = 'REMOTE' LIMIT 1",
            [sha],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
    })
    .await
}

pub(super) fn hand_over(
    db: &Database,
    transfers: &dyn Transfers,
    sha: &str,
    key: String,
    url: &str,
    headers: &[(String, String)],
    destination: &Path,
) {
    // Recorded first: a backend may report a failure before `enqueue` returns.
    db.originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(sha.to_owned(), key.clone());
    transfers.enqueue(&key, url, headers, destination);
}

/// Hands the download of the file with `sha` to the system, which goes on while the app is
/// suspended. Returns `false` when only this process can fetch it: no copy in the folder, or a
/// site that answers only the in-app browser.
pub(super) async fn enqueue(db: &Database, transfers: &dyn Transfers, sha: &str) -> Result<bool> {
    let Some((_, path)) = remote_row(db, sha).await? else {
        return Ok(false);
    };
    match sync::connected_folder(db).await {
        Ok(Some(folder)) => match listed_original(db, &folder, sha).await {
            Ok(Some((name, extension))) => {
                let (_, directory) = db.call(|c| synced_folder(c)).await?;
                let (url, headers) = folder.download_request(&format!("{MEDIA}{name}")).await?;
                let destination = directory.join(format!(".original-{sha}.{extension}"));
                let key = format!("{FOLDER_KEY}{sha}");
                hand_over(db, transfers, sha, key, &url, &headers, &destination);
                return Ok(true);
            }
            Ok(None) => {}
            Err(error) => eprintln!("Cannot list the sync folder for {sha}: {error}"),
        },
        Ok(None) => {}
        Err(error) => eprintln!("Cannot reach the sync folder for {sha}: {error}"),
    }
    let _writes = db.favorites.writes.lock().await;
    for (site, remote_id) in favorite_posts(db, path).await? {
        let plan = match favorite_library::plan(db, &Transport::default(), &site, &remote_id, None)
            .await
        {
            Ok(plan) => plan,
            Err(error) => {
                eprintln!(
                    "Cannot plan the download of {sha} from {}: {error}",
                    site.id
                );
                continue;
            }
        };
        let browser = crate::browser::get().is_some()
            && (crate::browser::serves(&plan.url)
                || crate::browser::media_site(&plan.url).is_some());
        if browser || tokio::fs::try_exists(&plan.target).await? {
            return Ok(false);
        }
        let mut headers: Vec<(String, String)> = booru_engines::headers(&site, true)?
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        headers.push(("user-agent".into(), USER_AGENT.into()));
        let provider = booru_favorites::provider(&site);
        let destination = plan.target.with_file_name(format!(
            "{}{sha}.{}",
            crate::favorite_library::PART_PREFIX,
            plan.extension
        ));
        let key = format!("{FAVORITE_KEY}{sha}:{provider}:{remote_id}");
        hand_over(
            db,
            transfers,
            sha,
            key,
            plan.url.as_str(),
            &headers,
            &destination,
        );
        return Ok(true);
    }
    Ok(false)
}

/// Adds the file a background transfer downloaded to `part`, or notes why it could not be.
pub(super) async fn install_transfer(db: &Database, key: &Key<'_>, part: &Path) -> Result<()> {
    let sha = key.sha();
    let Some((size, _)) = remote_row(db, sha).await? else {
        // The file arrived another way meanwhile, or left the library.
        return Ok(tokio::fs::remove_file(part).await?);
    };
    match key {
        Key::Folder { .. } => {
            if tokio::fs::metadata(part).await?.len() > u64::try_from(size).unwrap_or(0) {
                return Err(Error::Remote(
                    "A file in the sync folder is larger than expected.".into(),
                ));
            }
            let extension = part
                .extension()
                .and_then(|s| s.to_str())
                .ok_or_else(|| Error::Storage("A downloaded file has no extension.".into()))?;
            let hashed = part.to_owned();
            let got = tokio::task::spawn_blocking(move || library::sha256_of(&hashed))
                .await
                .map_err(|error| Error::Storage(error.to_string()))??;
            let (folder_id, directory) = db.call(|c| synced_folder(c)).await?;
            install_from_folder(db, &folder_id, &directory, sha, extension, part, Some(&got)).await
        }
        Key::Favorite {
            provider,
            remote_id,
            ..
        } => {
            let _writes = db.favorites.writes.lock().await;
            let Some((_, path)) = remote_row(db, sha).await? else {
                return Ok(tokio::fs::remove_file(part).await?);
            };
            if !is_favorite(db, path, provider, remote_id).await? {
                return Err(Error::Remote(
                    "This favorite was removed while its file was downloading.".into(),
                ));
            }
            let sites = boorus::sites(db).await?;
            let site = sites
                .iter()
                .find(|s| booru_favorites::provider(s) == *provider)
                .ok_or_else(|| Error::Remote("The site of this favorite was removed.".into()))?;
            favorite_library::adopt(db, &Transport::default(), site, remote_id, part).await?;
            Ok(())
        }
    }
}

/// A background transfer ended: adds its file to the library, or notes why it could not. See
/// [`transfers::finished`].
pub(crate) async fn transfer_finished(db: &Database, key: &str, outcome: Outcome) {
    let Some(parsed) = Key::parse(key) else {
        eprintln!("[developer] A background download reported a key GoonCave did not make: {key}");
        if let Outcome::Done(part) = outcome {
            remove_part(&part).await;
        }
        return;
    };
    let sha = parsed.sha();
    let forget = || {
        db.originals
            .enqueued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sha);
    };
    let result = match outcome {
        Outcome::Done(part) => {
            let installed = exclusive(db, sha, install_transfer(db, &parsed, &part)).await;
            if installed.is_err() {
                remove_part(&part).await;
            }
            installed
        }
        Outcome::Full => Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into()),
        // Dropped on purpose, or by the system: the next pass downloads it again if it is wanted.
        Outcome::Cancelled => return forget(),
        // Google Drive's login ends after an hour: the next pass sends a new one.
        Outcome::Expired if from_drive(db, &parsed).await => {
            forget();
            return wake_for_room(db);
        }
        // Not woken at once: a pass a minute later leaves Google the time to recover.
        Outcome::Busy(_) if from_drive(db, &parsed).await => return forget(),
        Outcome::Expired => Err(Error::Remote("The server refused the login.".into())),
        Outcome::Failed(message) | Outcome::Busy(message) => Err(Error::Remote(message)),
    };
    match result {
        Ok(()) => db.originals.disk_full.store(false, Ordering::Relaxed),
        Err(error) if is_full(&error) => {
            eprintln!("[developer] The device has no room for the original of {sha}");
            db.originals.disk_full.store(true, Ordering::Relaxed);
        }
        Err(error) => {
            eprintln!("Cannot fetch the original of {sha}: {error}");
            db.originals
                .failed
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(sha.to_owned());
        }
    }
    // Forgotten only now, so a pass meanwhile does not start the same download again.
    forget();
    wake_for_room(db);
}

/// Whether the transfer reads the connected Google Drive.
async fn from_drive(db: &Database, key: &Key<'_>) -> bool {
    matches!(key, Key::Folder { .. })
        && matches!(sync::connected_folder(db).await, Ok(Some(Folder::Drive(_))))
}

/// Starts a pass, which lists the folder again, once the queue has room for a batch.
fn wake_for_room(db: &Database) {
    let waiting = db
        .originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .len();
    if waiting <= MAX_OUTSTANDING / 2 {
        db.originals.wake.notify_one();
    }
}

pub(super) async fn remove_part(part: &Path) {
    if let Err(error) = tokio::fs::remove_file(part).await {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Cannot remove {}: {error}", part.display());
        }
    }
}

/// The transfers the system still runs from an earlier launch of the app, by key.
pub(crate) fn transfers_pending(db: &Database, keys: &[String]) {
    let mut enqueued = db
        .originals
        .enqueued
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    for key in keys {
        if let Some(parsed) = Key::parse(key) {
            enqueued.insert(parsed.sha().to_owned(), key.clone());
        }
    }
}

/// Fetches in the background every original this device keeps and lacks. With a background
/// download backend, the system downloads them, so the downloads go on while the app is suspended.
pub(super) async fn download(db: &Database, keep_all: bool) -> Result<()> {
    let keeps = if keep_all { "1" } else { KEPT };
    // In the Gallery's order, so the files it opens on come first.
    let ids: Vec<(String, String)> = db
        .call(move |c| {
            let mut s = c.prepare(&format!(
                "SELECT f.id, f.sha256 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                 WHERE f.location_type = 'REMOTE' AND f.sha256 NOT IN (SELECT sha256 FROM trash) AND {keeps}
                 ORDER BY f.gallery_at DESC, f.sha256 DESC, f.id"
            ))?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let ids: Vec<_> = {
        let failed = db
            .originals
            .failed
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        ids.into_iter()
            .filter(|(_, sha)| !failed.contains(sha))
            .collect()
    };
    let transfers = transfers::get();
    if let Some(transfers) = &transfers {
        let wanted: HashSet<&str> = ids.iter().map(|(_, sha)| sha.as_str()).collect();
        db.originals
            .enqueued
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|sha, key| {
                let keep = wanted.contains(sha.as_str());
                if !keep {
                    transfers.cancel(key);
                }
                keep
            });
    }
    let total = ids.len();
    for (done, (id, sha)) in ids.into_iter().enumerate() {
        db.originals.set_status(
            json!({"state": "downloading", "done": done, "total": total, "error": null}),
        );
        if let Some(transfers) = &transfers {
            // While the device is full one file is tried at a time, to find out when room returns.
            let limit = if db.originals.disk_full.load(Ordering::Relaxed) {
                1
            } else {
                MAX_OUTSTANDING
            };
            {
                let enqueued = db
                    .originals
                    .enqueued
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if enqueued.contains_key(&sha) {
                    continue;
                }
                if enqueued.len() >= limit {
                    break;
                }
            }
            match enqueue(db, transfers.as_ref(), &sha).await {
                Ok(true) => continue,
                Ok(false) => {}
                // The folder does not answer: every other file would fail too, and wait for a
                // restart. The next pass tries again.
                Err(error @ Error::Remote(_)) => return Err(error),
                Err(error) => {
                    eprintln!("Cannot start the download of {sha}: {error}");
                    db.originals
                        .failed
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(sha);
                    continue;
                }
            }
        }
        match fetch(db, &id).await {
            Ok(()) => db.originals.disk_full.store(false, Ordering::Relaxed),
            Err(error) if is_full(&error) => {
                eprintln!("[developer] The device has no room for the original of {sha}");
                db.originals.disk_full.store(true, Ordering::Relaxed);
                break;
            }
            Err(error) => {
                eprintln!("Cannot fetch the original of {sha}: {error}");
                db.originals
                    .failed
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(sha);
            }
        }
    }
    if db.originals.disk_full.load(Ordering::Relaxed) {
        return Err(Error::Storage(FULL.into()));
    }
    Ok(())
}
