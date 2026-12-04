//! Serving a library file's original: ranges, attachments and files outside the library.

use super::*;

pub(super) async fn content(
    State(database): State<Database>,
    Path(id): Path<String>,
    mut request: Request,
) -> Result<Response> {
    let lookup = id.clone();
    let remote: bool = database
        .call(move |c| {
            Ok(c.query_row(
                "SELECT location_type = 'REMOTE' FROM files WHERE id = ?1",
                [lookup],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
        })
        .await?;
    database.originals.opened(&id);
    if remote {
        if let Err(error) = crate::originals::fetch(&database, &id).await {
            return Ok((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": error.to_string()})),
            )
                .into_response());
        }
        database.originals.downloaded_by_opening(&id);
    }
    let library = database.clone();
    let resolved = database
        .call(move |connection| {
            let Some((path, metadata, hash)) = local_file(&library, connection, &id)? else {
                return Ok(None);
            };
            let modified = metadata.modified()?;
            let elapsed = modified
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| {
                    Error::Storage(format!("invalid media modification time: {error}"))
                })?;
            let etag = HeaderValue::from_str(&format!(
                "\"{hash}-{}-{}\"",
                metadata.len(),
                elapsed.as_millis()
            ))
            .map_err(|error| Error::Storage(format!("invalid media validator: {error}")))?;
            let modified =
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(elapsed.as_secs());
            Ok(Some((path, etag, modified)))
        })
        .await?;
    let Some((path, etag, modified)) = resolved else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "File not found."})),
        )
            .into_response());
    };
    if request
        .headers()
        .get(header::IF_RANGE)
        .is_some_and(|validator| {
            validator != etag
                && validator
                    .to_str()
                    .ok()
                    .and_then(|value| httpdate::parse_http_date(value).ok())
                    .is_none_or(|date| date < modified)
        })
    {
        request.headers_mut().remove(header::RANGE);
    }
    let not_modified = request
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').any(|value| {
                let value = value.trim().strip_prefix("W/").unwrap_or(value.trim());
                value == "*" || value == etag.to_str().expect("validated header")
            })
        });
    let download = request
        .uri()
        .query()
        .is_some_and(|query| query.split('&').any(|pair| pair == "download=1"));
    let disposition = download.then(|| attachment(&path));
    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ServeFile::new(path)
            .oneshot(request)
            .await
            .unwrap_or_else(|never| match never {})
            .map(Body::new)
    };
    if let Some(disposition) = disposition {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disposition);
    }
    response.headers_mut().insert(header::ETAG, etag);
    // The ETag lets the web view revalidate with a cheap 304 instead of rereading the file.
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    response.headers_mut().insert(
        header::LAST_MODIFIED,
        HeaderValue::from_str(&httpdate::fmt_http_date(modified)).expect("formatted HTTP date"),
    );
    Ok(response)
}

/// The file on this device for the library file `id`, with its metadata and hash, or None when
/// its row or the file itself is gone. Runs on the database thread.
pub(crate) fn local_file(
    database: &Database,
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<Option<(PathBuf, std::fs::Metadata, String)>> {
    let record: Option<(String, String, String)> = connection
        .query_row(
            "SELECT files.path, folders.path, files.sha256 FROM files JOIN library_folders AS folders ON files.folder_id = folders.id
             WHERE files.id = ?1 AND folders.user_id = ?2 AND folders.type = 'LOCAL'",
            params![id, OWNER_ID],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((path, root, hash)) = record else {
        return Ok(None);
    };
    let found = database
        .library()
        .resolve_file(std::path::Path::new(&root), std::path::Path::new(&path))
        .and_then(|path| Ok((std::fs::metadata(&path)?, path)));
    match found {
        Ok((metadata, path)) => Ok(Some((path, metadata, hash))),
        // The row outlives a file or folder removed outside the app until the next scan.
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// `attachment` with an ASCII fallback name and the exact UTF-8 name, as browsers expect.
pub(super) fn attachment(path: &std::path::Path) -> HeaderValue {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".into());
    let ascii: String = name
        .chars()
        .map(|character| match character {
            '"' | '\\' => '_',
            ' '..='~' => character,
            _ => '_',
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect();
    HeaderValue::from_str(&format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"
    ))
    .expect("visible ASCII header")
}
