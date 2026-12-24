//! Library folders, uploads and imports from paths.

use super::*;

pub(super) async fn folders(State(database): State<Database>) -> Result<Json<Value>> {
    database
        .call(|connection| {
            let mut statement = connection.prepare(
                "SELECT id, user_id, path, type, created_at, updated_at, last_scan_at FROM library_folders
                 WHERE user_id = ?1 ORDER BY path",
            )?;
            let folders = statement
                .query_map([OWNER_ID], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?, "userId": row.get::<_, String>(1)?,
                        "path": row.get::<_, String>(2)?, "type": row.get::<_, String>(3)?,
                        "createdAt": row.get::<_, String>(4)?, "updatedAt": row.get::<_, String>(5)?,
                        "lastScanAt": row.get::<_, Option<String>>(6)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Json(json!({"folders": folders})))
        })
        .await
}

/// Records that wait to apply: the total, then those of files this device has not received, and
/// of sites it does not have (a record whose file is here). Records of files deleted here, and
/// those that need a site removed here, are kept in case the file or the site comes back, and do
/// not count. A site is removed when its record was applied and no site has its key or address.
pub(crate) const WAITING_BY_CAUSE: &str = "
    WITH removed_sites AS (
        SELECT json_extract(record_key, '$[0]') AS site FROM sync_records WHERE kind = 'site' AND applied = 1
        EXCEPT SELECT preset_key FROM user_booru_sites
        EXCEPT SELECT 'url:' || base_url FROM user_booru_sites
    ), waiting AS (
        SELECT kind, CASE
            WHEN kind = 'favorite' THEN json_extract(data, '$.sha256')
            WHEN kind IN ('file', 'suppression', 'vote', 'source', 'read_file', 'opened_file', 'tag', 'relation')
                THEN substr(record_key, 3, 64)
        END AS sha, CASE
            WHEN kind IN ('read_post', 'pool', 'favorite_choice') THEN json_extract(record_key, '$[0]')
            -- These apply without their site when they name it by a preset key.
            WHEN kind = 'favorite' AND record_key LIKE '[\"url:%' THEN json_extract(record_key, '$[0]')
            WHEN kind = 'tag' AND record_key LIKE '%\"url:%' THEN json_extract(record_key, '$[2]')
            WHEN kind = 'relation' AND record_key LIKE '%\"url:%' THEN json_extract(record_key, '$[1]')
        END AS site
        FROM sync_records WHERE applied = 0
    ), placed AS (
        SELECT kind, sha,
            sha IN (SELECT sha256 FROM trash) OR EXISTS (SELECT 1 FROM sync_records removed
                WHERE removed.kind = 'file' AND removed.record_key = json_array(waiting.sha)
                  AND removed.applied = 3)
                OR coalesce(site IN (SELECT site FROM removed_sites), 0) AS deleted,
            EXISTS (SELECT 1 FROM files WHERE sha256 = waiting.sha) AS here
        FROM waiting
    )
    SELECT coalesce(sum(NOT coalesce(deleted, 0)), 0),
        coalesce(sum(sha IS NOT NULL AND NOT deleted AND NOT here), 0),
        coalesce(sum(NOT coalesce(deleted, 0)
            AND (kind IN ('read_post', 'favorite_choice') OR (kind IN ('tag', 'relation', 'favorite') AND here))), 0)
    FROM placed";

/// A number that changes whenever the gallery's files, tags, stars or favorites change. Screens
/// compare it with the last one they read; its value means nothing on its own.
pub(super) async fn version(State(database): State<Database>) -> Json<Value> {
    Json(json!({"version": database.library_version.load(Ordering::Relaxed)}))
}

/// How far the library scan is, and how many synced or imported records still wait for a file.
pub(crate) async fn progress(State(database): State<Database>) -> Result<Json<Value>> {
    let scanning = database.scan.running.load(Ordering::Relaxed);
    let found = database.scan.found();
    database
        .call(move |connection| {
            let files: i64 = connection.query_row(
                "SELECT count(*) FROM files JOIN library_folders ON library_folders.id = files.folder_id",
                [],
                |row| row.get(0),
            )?;
            let (waiting, missing, sites): (i64, i64, i64) = connection.query_row(
                WAITING_BY_CAUSE,
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            Ok(Json(json!({"scanning": scanning, "files": files, "found": found, "waiting": waiting,
                "waitingFor": {"missingFiles": missing, "missingSites": sites,
                    "other": waiting - missing - sites}})))
        })
        .await
}

pub(super) async fn add_folder(State(database): State<Database>) -> Error {
    Error::Invalid(format!(
        "GoonCave keeps your library in {}. Create a subfolder there to add a folder.",
        database.library().root.display()
    ))
}

pub(super) async fn remove_folder(State(database): State<Database>) -> Error {
    Error::Invalid(format!(
        "Folders follow the subfolders of {}. Move or delete the subfolder there to remove it.",
        database.library().root.display()
    ))
}

pub(super) fn upload_name(name: Option<&str>) -> Option<String> {
    let name = FsPath::new(name?.trim()).file_name()?.to_str()?;
    (name != "." && name != "..").then(|| name.to_owned())
}

/// Creates `name` in `folder`, or `stem (2).ext`, `stem (3).ext`… when that name is taken.
/// Returns the open file, the name it got and its path.
pub(super) async fn create_free(
    folder: &FsPath,
    name: &str,
) -> std::io::Result<(tokio::fs::File, String, PathBuf)> {
    let path = FsPath::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let extension = path.extension().and_then(|extension| extension.to_str());
    // A name too long for the file system would fail the whole upload, not just this file.
    let mut candidate = if name.len() > MAX_NAME_BYTES {
        fit_name(stem, &extension.map_or(String::new(), |e| format!(".{e}")))
    } else {
        name.to_owned()
    };
    let mut number = 1;
    loop {
        let target = folder.join(&candidate);
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .await
        {
            Ok(file) => return Ok((file, candidate, target)),
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists && number < MAX_NAME_TRIES =>
            {
                number += 1;
                let suffix = match extension {
                    Some(extension) => format!(" ({number}).{extension}"),
                    None => format!(" ({number})"),
                };
                // A name that was just short enough would not fit with its number.
                candidate = fit_name(stem, &suffix);
            }
            Err(error) => return Err(error),
        }
    }
}

/// `stem` cut at a character boundary so that it and `suffix` fit in [`MAX_NAME_BYTES`].
fn fit_name(stem: &str, suffix: &str) -> String {
    let mut cut = MAX_NAME_BYTES.saturating_sub(suffix.len()).min(stem.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{suffix}", &stem[..cut])
}

pub(super) async fn upload(
    State(database): State<Database>,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> Result<Response> {
    let lookup = id.clone();
    let folder: Option<String> = database
        .call(move |connection| {
            Ok(connection
                .query_row(
                    "SELECT path FROM library_folders WHERE id = ?1 AND user_id = ?2 AND type = 'LOCAL'",
                    params![lookup, OWNER_ID],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await?;
    let Some(folder) = folder else {
        return Ok(not_found("Folder"));
    };
    let folder = database.library().resolve_folder(FsPath::new(&folder))?;
    let mut uploaded = Vec::new();
    let mut rejected = Vec::new();
    // Each file costs a few FFmpeg runs; a batch would otherwise wait for them one after another.
    let processing = Arc::new(Semaphore::new(
        std::thread::available_parallelism().map_or(2, |count| count.get().min(4)),
    ));
    let mut imports = JoinSet::new();
    let read: Result<()> = async {
        while let Some(mut field) = multipart
            .next_field()
            .await
            .map_err(|error| Error::Invalid(format!("Upload interrupted: {error}")))?
        {
            let Some(original) = field.file_name().map(str::to_owned) else {
                continue;
            };
            let reject = |name: &str, reason: &str| json!({"name": name, "reason": reason});
            let Some(name) = upload_name(Some(&original)) else {
                rejected.push(reject(original.trim(), "Invalid file name"));
                continue;
            };
            let kind = match upload_kind(&folder.join(&name)) {
                Ok(kind) => kind,
                Err(reason) => {
                    rejected.push(reject(&name, reason));
                    continue;
                }
            };
            let (mut file, name, target) = match create_free(&folder, &name).await {
                Ok(created) => created,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    rejected.push(reject(
                        &name,
                        "A file with this name already exists in the folder",
                    ));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let written: Result<()> = async {
                while let Some(chunk) = field
                    .chunk()
                    .await
                    .map_err(|error| Error::Invalid(format!("Upload interrupted: {error}")))?
                {
                    file.write_all(&chunk).await?;
                }
                file.flush().await?;
                Ok(())
            }
            .await;
            drop(file);
            if let Err(error) = written {
                discard(&target).await;
                return Err(error);
            }
            let permit = processing
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| Error::Storage("upload queue closed".into()))?;
            let (database, folder_id, index) = (database.clone(), id.clone(), imports.len());
            imports.spawn(async move {
                let _permit = permit;
                (
                    index,
                    import_upload(&database, &folder_id, &target, kind)
                        .await
                        .map_err(|reason| (name.clone(), reason))
                        .map(|file_id| json!({"name": name, "fileId": file_id})),
                )
            });
        }
        Ok(())
    }
    .await;
    let mut imported = imports.join_all().await;
    imported.sort_by_key(|(index, _)| *index);
    for (_, result) in imported {
        match result {
            Ok(file) => uploaded.push(file),
            Err((name, reason)) => rejected.push(json!({"name": name, "reason": reason})),
        }
    }
    if !uploaded.is_empty() {
        crate::duplicate_policy::notify(&database, "local-library-changed").await;
    }
    // Fields read before a failure still finish, so a refused file never stays on disk and an
    // added one is checked for duplicates.
    read?;
    if uploaded.is_empty() && rejected.is_empty() {
        return Err(Error::Invalid("No files were provided".into()));
    }
    Ok(Json(json!({"uploaded": uploaded, "rejected": rejected})).into_response())
}

/// The media kind of a file to add, or why it is refused.
pub(super) fn upload_kind(target: &FsPath) -> std::result::Result<media::MediaKind, &'static str> {
    media::detect_kind(target).ok_or_else(|| {
        let raw = target
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                RAW_PHOTO_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
            });
        if raw {
            "RAW photos are not supported. Export the photo as JPEG and upload it again."
        } else {
            "Unsupported file type"
        }
    })
}

/// Copies files from this device into the library root, with the checks of an upload. Returns
/// `{uploaded: [{name, fileId}], rejected: [{name, reason}]}` like the upload route.
pub async fn import_paths(database: &Database, paths: Vec<PathBuf>) -> Result<Value> {
    Ok(import_sources(database, paths).await?.0)
}

/// [`import_paths`], plus the paths of the files that were added. A file can get another name
/// than its source's (`stem (2).ext`), so the answer's names cannot tell which source it was.
pub(crate) async fn import_sources(
    database: &Database,
    paths: Vec<PathBuf>,
) -> Result<(Value, Vec<PathBuf>)> {
    let root = database.library().root.clone();
    let lookup = root.to_string_lossy().into_owned();
    let folder_id: Option<String> = database
        .call(move |connection| {
            Ok(connection
                .query_row(
                    "SELECT id FROM library_folders WHERE path = ?1 AND user_id = ?2 AND type = 'LOCAL'",
                    params![lookup, OWNER_ID],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await?;
    // The first scan creates the folder rows a moment after the app starts.
    let folder_id = folder_id.ok_or(Error::Unavailable(
        "The library is still being prepared. Try again in a moment.",
    ))?;
    let mut uploaded = Vec::new();
    let mut rejected = Vec::new();
    let mut added = Vec::new();
    for source in paths {
        let original = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let Some(name) = upload_name(original.as_deref()) else {
            rejected
                .push(json!({"name": source.display().to_string(), "reason": "Invalid file name"}));
            continue;
        };
        let kind = match upload_kind(&root.join(&name)) {
            Ok(kind) => kind,
            Err(reason) => {
                rejected.push(json!({"name": name, "reason": reason}));
                continue;
            }
        };
        // A folder, or a device file that never ends, is not something to copy.
        if !tokio::fs::metadata(&source)
            .await
            .is_ok_and(|metadata| metadata.is_file())
        {
            rejected.push(json!({"name": name, "reason": "Only files can be added, not folders"}));
            continue;
        }
        let copied: std::io::Result<(String, PathBuf)> = async {
            let mut from = tokio::fs::File::open(&source).await?;
            let (mut to, created_name, target) = create_free(&root, &name).await?;
            let copied = tokio::io::copy(&mut from, &mut to)
                .await
                .and(to.flush().await);
            if copied.is_err() {
                drop(to);
                discard(&target).await;
            }
            copied.map(|()| (created_name, target))
        }
        .await;
        match copied {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                rejected.push(json!({"name": name, "reason": "A file with this name already exists in the folder"}));
            }
            Err(error) => {
                eprintln!("Cannot copy {} into the library: {error}", source.display());
                rejected.push(json!({"name": name, "reason": "GoonCave could not read this file"}));
            }
            Ok((name, target)) => match import_upload(database, &folder_id, &target, kind).await {
                Ok(file_id) => {
                    uploaded.push(json!({"name": name, "fileId": file_id}));
                    added.push(source);
                }
                Err(reason) => rejected.push(json!({"name": name, "reason": reason})),
            },
        }
    }
    if !uploaded.is_empty() {
        crate::duplicate_policy::notify(database, "local-library-changed").await;
    }
    Ok((json!({"uploaded": uploaded, "rejected": rejected}), added))
}

/// Checks and indexes one written upload; on failure removes it and returns the reason to show.
pub(super) async fn import_upload(
    database: &Database,
    folder_id: &str,
    target: &FsPath,
    kind: media::MediaKind,
) -> std::result::Result<String, &'static str> {
    // The extension is only a label: a script renamed to .jpg is refused.
    let reason = if media::content_matches(target, kind).await {
        let indexed: Result<String> = async {
            let metadata = tokio::fs::metadata(target).await?;
            let size = i64::try_from(metadata.len())
                .map_err(|_| Error::Storage("file too large".into()))?;
            let scanned = library::process(
                database,
                target,
                size,
                library::iso_millis(metadata.modified()?),
                None,
            )
            .await?;
            let folder_id = folder_id.to_owned();
            database
                .call(move |connection| {
                    let tx = connection.transaction()?;
                    let id = library::upsert(&tx, &folder_id, &scanned)?;
                    // An explicit import restores even a reused synced row; a scan must not.
                    tx.execute("DELETE FROM trash WHERE sha256 = ?1", [&scanned.sha256])?;
                    // Content added again goes to the top of the Gallery, not to its old date.
                    tx.execute(
                        "UPDATE files SET raised_at = ?2, gallery_at = ?2 WHERE sha256 = ?1",
                        params![&scanned.sha256, crate::sync::now()],
                    )?;
                    tx.commit()?;
                    Ok(id)
                })
                .await
        }
        .await;
        match indexed {
            Ok(file_id) => return Ok(file_id),
            Err(error) => {
                eprintln!("Cannot import upload {}: {error}", target.display());
                "GoonCave could not read this file"
            }
        }
    } else {
        "File content does not match its extension"
    };
    discard(target).await;
    Err(reason)
}

/// Removes a file written into the library that was not added to it. One left behind would be
/// found by the next folder scan, so a failure is logged.
pub(super) async fn discard(target: &FsPath) {
    if let Err(error) = tokio::fs::remove_file(target).await {
        eprintln!(
            "Cannot remove {}, which was not added to the library: {error}",
            target.display()
        );
    }
}
