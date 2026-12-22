//! HTTP routes for originals: settings, previews, files kept by hand, freeing space and the trash.

use super::*;

// ---- Routes ------------------------------------------------------------------------------

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/originals", get(get_settings).put(put_settings))
        .route("/originals/preview", get(preview))
        .route("/files/{id}/keep", get(get_keep).put(put_keep))
        .route("/files/{id}/release", post(release_opened))
        .route("/trash", get(trash))
        .route("/trash/settings", get(get_trash).put(put_trash))
        .route("/trash/empty", post(empty))
        .route("/trash/{sha}/restore", post(restore))
}

pub(super) async fn get_settings(State(db): State<Database>) -> Result<Json<Value>> {
    let connected = db
        .call(|c| Ok(read_setting(c, "sync.webdav", &Value::Null)?.is_object()))
        .await?;
    let (settings, local_bytes) = db
        .call(|c| {
            let bytes: i64 = c.query_row(
                "SELECT coalesce(sum(size), 0) FROM (SELECT max(f.size_bytes) AS size FROM files f
                 JOIN library_folders lf ON lf.id = f.folder_id WHERE f.location_type = 'LOCAL' GROUP BY f.sha256)",
                [],
                |r| r.get(0),
            )?;
            Ok((settings(c)?, bytes))
        })
        .await?;
    let status = db
        .originals
        .status
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let status = if status.is_null() { json!({}) } else { status };
    Ok(Json(json!({
        "upload": settings.upload,
        "keepAll": settings.keep_all,
        "defaultKeepAll": DEFAULT_KEEP_ALL,
        "folderConnected": connected,
        "localBytes": local_bytes,
        "status": status,
    })))
}

pub(super) async fn put_settings(
    State(db): State<Database>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let invalid = || Error::Invalid("Send upload and keepAll as true or false.".into());
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let upload = match body.get("upload") {
        None => None,
        Some(value) => Some(value.as_bool().ok_or_else(invalid)?),
    };
    let keep_all = match body.get("keepAll") {
        None => None,
        Some(value) => Some(value.as_bool().ok_or_else(invalid)?),
    };
    db.call(move |c| {
        let current = settings(c)?;
        write_setting(
            c,
            SETTINGS_KEY,
            &json!({
                "upload": upload.unwrap_or(current.upload),
                "keepAll": keep_all.unwrap_or(current.keep_all),
            }),
        )
    })
    .await?;
    db.originals
        .failed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clear();
    db.originals.wake.notify_one();
    get_settings(State(db)).await
}

/// What `keepAll` would download, at most what it would free on this device, and the favorites
/// that would stay because their site no longer offers the post.
pub(super) async fn preview(
    State(db): State<Database>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let keeps = match query.get("keepAll").map(String::as_str) {
        Some("true") => "1",
        Some("false") => KEPT,
        _ => return Err(Error::Invalid("keepAll must be true or false.".into())),
    };
    // Favorites whose post the site no longer offers, and that the sync folder lacks, stay.
    let stays = format!(
        "(EXISTS (SELECT 1 FROM favorite_items fav WHERE fav.user_id = lf.user_id AND fav.file_path = f.path)
          AND NOT EXISTS ({OFFERED}) AND f.sha256 NOT IN (SELECT sha256 FROM sync_folder_originals))"
    );
    let (download, free, staying) = db
        .call(move |c| {
            let count = |location: &str, condition: &str| -> Result<(i64, i64)> {
                Ok(c.query_row(
                    &format!("SELECT count(*), coalesce(sum(size), 0) FROM (SELECT max(f.size_bytes) AS size FROM files f
                     JOIN library_folders lf ON lf.id = f.folder_id
                     WHERE f.location_type = ?1 AND f.sha256 NOT IN (SELECT sha256 FROM trash) AND {condition} GROUP BY f.sha256)"),
                    [location],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            };
            Ok((
                count("REMOTE", keeps)?,
                count("LOCAL", &format!("NOT ({keeps}) AND NOT {stays}"))?,
                count("LOCAL", &format!("NOT ({keeps}) AND {stays}"))?,
            ))
        })
        .await?;
    Ok(Json(json!({
        "download": {"files": download.0, "bytes": download.1},
        "free": {"files": free.0, "bytes": free.1},
        "staying": {"files": staying.0, "bytes": staying.1},
    })))
}

/// Deletes from this device the originals that have a copy elsewhere: in the sync folder, or
/// on a booru for a favorite its site still lists. Files kept by hand and files opened
/// lately stay. The files stay in the library as missing on this device.
pub(super) async fn free_space(db: &Database, listing: &Listing) -> Result<()> {
    free_space_of(db, listing, None, false).await
}

/// `free_space` limited to the file with this SHA-256 when one is given. `just_downloaded` says
/// that this device got the file moments ago, so a booru favorite needs no recent listing.
pub(super) async fn free_space_of(
    db: &Database,
    listing: &Listing,
    only: Option<&str>,
    just_downloaded: bool,
) -> Result<()> {
    let only = only.map(str::to_owned);
    let rows: Vec<(String, String, String, String, bool)> = db
        .call(move |c| {
            let mut s = c.prepare(&format!(
                "SELECT f.id, f.sha256, f.path, lf.path,
                   {}
                 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                 WHERE f.location_type = 'LOCAL' AND NOT ({KEPT})
                   AND (?1 IS NULL OR f.sha256 = ?1)
                   AND NOT EXISTS(SELECT 1 FROM files r WHERE r.sha256 = f.sha256 AND r.location_type = 'REMOTE')",
                on_booru(just_downloaded)
            ))?;
            let rows = s
                .query_map([only], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let recent: HashSet<String> = {
        let mut opened = db
            .originals
            .opened
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        opened.retain(|_, at| at.elapsed() < OPEN_GRACE);
        opened.keys().cloned().collect()
    };
    // Two copies of the same content on this device: one stays, so no two rows share a remote path.
    let mut freed = HashSet::new();
    for (id, sha, path, root, on_booru) in rows {
        let copied = on_booru || listing.media.contains_key(&sha);
        if !copied || recent.contains(&id) || !freed.insert(sha.clone()) {
            continue;
        }
        // A scan that started after the caller checked would read this row before it moves.
        let Ok(_freeing) = db.scan.lock.try_write() else {
            return Ok(());
        };
        // Its folder is gone or was replaced; the next scan sorts this file out.
        let Ok(local) = db
            .library()
            .resolve_file(Path::new(&root), Path::new(&path))
        else {
            continue;
        };
        // The row moves to the synced copy before the file goes, so a scan never sees a LOCAL
        // row without its file. A file left behind by a failed removal is claimed again.
        db.call(move |c| {
            let tx = c.transaction()?;
            let (folder, directory) = synced_folder(&tx)?;
            let remote = directory.join(&sha).to_string_lossy().into_owned();
            tx.execute(
                &format!("UPDATE files SET folder_id = ?2, path = ?3, location_type = 'REMOTE', updated_at = {NOW} WHERE id = ?1"),
                params![id, folder, remote],
            )?;
            tx.execute(
                "UPDATE favorite_items SET file_path = ?2 WHERE user_id = ?3 AND file_path = ?1",
                params![path, remote, OWNER_ID],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        match tokio::fs::remove_file(&local).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) async fn get_keep(
    State(db): State<Database>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Value>> {
    let (kept, location) = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM kept_files k WHERE k.sha256 = f.sha256), f.location_type FROM files f WHERE f.id = ?1",
                [id],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?)
        })
        .await?
        .ok_or_else(|| Error::Invalid("File not found.".into()))?;
    Ok(Json(json!({"kept": kept, "locationType": location})))
}

/// Keeps a file on this device whatever the setting, downloading it when it is missing, or lets
/// the setting decide again. A file that this call downloaded leaves the device again when it
/// is no longer kept, as long as another copy exists; one that was already here stays until the
/// next clean-up.
pub(super) async fn put_keep(
    State(db): State<Database>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let keep = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|body| body["kept"].as_bool())
        .ok_or_else(|| Error::Invalid("Send kept as true or false.".into()))?;
    let lookup = id.clone();
    let opened_download = db
        .originals
        .downloaded_by_opening
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    let found = db
        .call(move |c| {
            let Some((sha, location)) = c
                .query_row(
                    "SELECT sha256, location_type FROM files WHERE id = ?1",
                    [&lookup],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            else {
                return Ok(None);
            };
            if keep {
                c.execute(
                    "INSERT OR IGNORE INTO kept_files (sha256, downloaded) VALUES (?1, ?2)",
                    params![sha, location == "REMOTE" || opened_download],
                )?;
                return Ok(Some((sha, false)));
            }
            let downloaded = c
                .query_row(
                    "SELECT downloaded FROM kept_files WHERE sha256 = ?1",
                    [&sha],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false);
            c.execute("DELETE FROM kept_files WHERE sha256 = ?1", [&sha])?;
            Ok(Some((sha, downloaded)))
        })
        .await?;
    let Some((sha, downloaded)) = found else {
        return Err(Error::Invalid("File not found.".into()));
    };
    if keep {
        fetch(&db, &id).await?;
    } else {
        // Keeping it downloaded it, which counts as opening it: without this it would stay a day.
        db.originals.release(&id);
        let keeps_all = db.call(|c| Ok(settings(c)?.keep_all)).await?;
        if downloaded && !keeps_all {
            // The file is no longer kept either way, and the worker frees it later.
            if let Err(error) = free_unused(&db, &sha, false).await {
                eprintln!("[developer] A file no longer kept stays for now: {error}");
            }
        }
        db.originals.wake.notify_one();
    }
    get_keep(State(db), axum::extract::Path(id)).await
}

/// Frees the original with this SHA-256 when another copy exists and nothing keeps it here.
/// A running scan may be finding originals right now, so it waits for the next clean-up.
pub(super) async fn free_unused(db: &Database, sha: &str, just_downloaded: bool) -> Result<()> {
    if db.scan.running.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let lookup = sha.to_owned();
    let offered = db
        .call(move |c| {
            Ok(c.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM files f JOIN library_folders lf ON lf.id = f.folder_id
                       WHERE f.sha256 = ?1 AND f.location_type = 'LOCAL' AND {})",
                    on_booru(just_downloaded)
                ),
                [lookup],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .await?;
    // A favorite's other copy is on its booru. Asking the folder too would hold the favorites
    // sync, and the openings that wait for it, while the folder cannot be reached.
    let folder = if offered {
        None
    } else {
        sync::connected_folder(db).await?
    };
    let listing = match folder {
        Some(folder) => listing(db, &folder, false).await?,
        None => Arc::new(Listing::default()),
    };
    free_space_of(db, &listing, Some(sha), just_downloaded).await
}

pub(super) async fn sha_of(db: &Database, file_id: &str) -> Result<Option<String>> {
    let lookup = file_id.to_owned();
    db.call(move |c| {
        Ok(
            c.query_row("SELECT sha256 FROM files WHERE id = ?1", [lookup], |r| {
                r.get::<_, String>(0)
            })
            .optional()?,
        )
    })
    .await
}

/// A favorite the account sync just downloaded leaves the device again unless the device keeps
/// every file: the download gave it its identity and thumbnail, and the booru has the original.
pub(crate) async fn free_imported_favorite(db: &Database, file_id: &str) -> Result<()> {
    if db.call(|c| settings(c)).await?.keep_all {
        return Ok(());
    }
    let sha = sha_of(db, file_id).await?;
    match sha {
        Some(sha) => free_unused(db, &sha, true).await,
        None => Ok(()),
    }
}

/// The person closed the file. An original that opening it downloaded leaves the device again,
/// unless it is kept or the device keeps every file; one that was here before stays.
pub(super) async fn release_opened(
    State(db): State<Database>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::http::StatusCode> {
    let downloaded = db
        .originals
        .downloaded_by_opening
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
    if !downloaded {
        // A file that was here before keeps the grace of its last opening.
        return Ok(axum::http::StatusCode::NO_CONTENT);
    }
    db.originals.release(&id);
    let sha = sha_of(&db, &id).await?;
    let keeps_all = db.call(|c| Ok(settings(c)?.keep_all)).await?;
    if let Some(sha) = sha.filter(|_| !keeps_all) {
        free_unused(&db, &sha, true).await?;
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub(super) async fn trash(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| {
        let mut s = c.prepare(&format!(
            "SELECT f.*, NULL AS vote_score, NULL AS next_vote_at, '[]' AS favorite_providers, 0 AS has_relations, 0 AS provider_gif,
               t.trashed_at, strftime('%Y-%m-%dT%H:%M:%fZ', t.trashed_at, '+{TRASH_DAYS} days') AS purge_at
             FROM trash t JOIN files f ON f.id = (SELECT id FROM files WHERE sha256 = t.sha256 ORDER BY location_type, created_at LIMIT 1)
             ORDER BY t.trashed_at DESC"
        ))?;
        let files = s
            .query_map([], |r| {
                let mut file = crate::files::file_json(r)?;
                file["trashedAt"] = json!(r.get::<_, String>("trashed_at")?);
                file["purgeAt"] = json!(r.get::<_, String>("purge_at")?);
                Ok(file)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Json(json!({"files": files, "days": TRASH_DAYS})))
    })
    .await
}

pub(super) async fn get_trash(State(db): State<Database>) -> Result<Json<Value>> {
    let enabled = db
        .call(|c| read_setting(c, TRASH_KEY, &json!(true)))
        .await?
        .as_bool()
        != Some(false);
    Ok(Json(json!({"enabled": enabled, "days": TRASH_DAYS})))
}

pub(super) async fn put_trash(
    State(db): State<Database>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| Error::Invalid("Send enabled as true or false.".into()))?;
    let enabled = body["enabled"]
        .as_bool()
        .ok_or_else(|| Error::Invalid("Send enabled as true or false.".into()))?;
    db.call(move |c| write_setting(c, TRASH_KEY, &json!(enabled)))
        .await?;
    get_trash(State(db)).await
}

pub(super) async fn restore(
    State(db): State<Database>,
    UrlPath(sha): UrlPath<String>,
) -> Result<Json<Value>> {
    let restored = db
        .call(move |c| {
            Ok(c.execute(
                &format!(
                    "DELETE FROM trash WHERE sha256 = ?1 AND trashed_at > {}",
                    purge_before()
                ),
                [sha],
            )?)
        })
        .await?;
    if restored == 0 {
        return Err(Error::Invalid(
            "This file is no longer in the trash: it was deleted for good.".into(),
        ));
    }
    Ok(Json(json!({"status": "restored"})))
}

pub(super) async fn empty(State(db): State<Database>) -> Result<Json<Value>> {
    let at = purge_before();
    db.call(move |c| {
        c.execute(
            &format!("UPDATE trash SET trashed_at = {at} WHERE trashed_at > {at}"),
            [],
        )?;
        Ok(())
    })
    .await?;
    let folder = sync::connected_folder(&db).await?;
    purge(&db, folder.as_ref()).await?;
    Ok(Json(json!({"status": "emptied"})))
}
