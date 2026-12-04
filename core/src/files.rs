use std::{
    path::{Path as FsPath, PathBuf},
    sync::{atomic::Ordering, Arc},
};

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use rusqlite::{params, params_from_iter, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::HashMap;
use tokio::{io::AsyncWriteExt, sync::Semaphore, task::JoinSet};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::{
    db::{Database, OWNER_ID},
    library::{self, NOW},
    media, Error, Result,
};

mod imports;
mod posts;
mod reading;
pub use imports::import_paths;
use reading::*;
pub(crate) use {imports::*, posts::*};

const MAX_PAGE: i64 = 1000;
const MAX_READ_KEYS: usize = 500;
const MAX_READ_KEY_LENGTH: usize = 256;
const MAX_UPLOAD_BYTES: usize = 500 * 1024 * 1024;
const MAX_NAME_TRIES: u32 = 1000;
/// The longest file name, in bytes, on the file systems the library lives on (ext4, APFS).
const MAX_NAME_BYTES: usize = 255;
const RAW_PHOTO_EXTENSIONS: &[&str] = &["dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2"];

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/files", get(list))
        .route("/files/{id}", delete(remove))
        .route("/files/{id}/star", post(star))
        .route("/files/{id}/relations", get(relations))
        .route("/files/{id}/pools", get(pools))
        .route("/files/{id}/comments", get(comments))
        .route("/files/{id}/site-info", get(site_info))
        .route("/files/{id}/source-text", get(source_text))
        .route("/library/progress", get(progress))
        .route("/library/version", get(version))
        .route("/folders", get(folders).post(add_folder))
        .route("/folders/{id}", delete(remove_folder))
        .route(
            "/folders/{id}/uploads",
            post(upload).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
        .route("/thumbnails/{name}", get(thumbnail))
        .route("/read-marks", post(mark_read).delete(clear_read))
}

pub(crate) fn not_found(what: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error": format!("{what} not found")})),
    )
        .into_response()
}

pub(crate) fn thumb_url(thumb: Option<&str>) -> Option<String> {
    thumb.and_then(|thumb| {
        FsPath::new(thumb)
            .file_name()
            .map(|name| format!("/thumbnails/{}", name.to_string_lossy()))
    })
}

pub(crate) fn file_json(row: &Row) -> rusqlite::Result<Value> {
    let thumb: Option<String> = row.get("thumb_path")?;
    let thumb_url = thumb_url(thumb.as_deref());
    let sha: String = row.get("sha256")?;
    let path: String = row.get("path")?;
    let location: String = row.get("location_type")?;
    let provider_gif = location == "REMOTE" && row.get::<_, bool>("provider_gif")?;
    let preview_problem = thumb
        .is_none()
        .then(|| crate::originals::preview_problem(&sha))
        .flatten();
    Ok(json!({
        "id": row.get::<_, String>("id")?,
        "folderId": row.get::<_, String>("folder_id")?,
        "locationType": location,
        "path": &path,
        "sizeBytes": row.get::<_, i64>("size_bytes")?,
        "mtime": row.get::<_, String>("mtime")?,
        "sha256": row.get::<_, String>("sha256")?,
        "phash": row.get::<_, Option<String>>("phash")?,
        "mediaType": row.get::<_, String>("media_type")?,
        "width": row.get::<_, Option<i64>>("width")?,
        "height": row.get::<_, Option<i64>>("height")?,
        "durationMs": row.get::<_, Option<i64>>("duration_ms")?,
        "thumbPath": thumb,
        "thumbUrl": thumb_url,
        "providerGif": provider_gif,
        "previewProblem": preview_problem,
        "unreadable": crate::media::unreadable(FsPath::new(&path)),
        "stars": row.get::<_, Option<i64>>("vote_score")?.unwrap_or(0),
        "nextStarAt": row.get::<_, Option<String>>("next_vote_at")?,
        "providers": {},
        "favoriteProviders": serde_json::from_str::<Value>(&row.get::<_, String>("favorite_providers")?).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0,rusqlite::types::Type::Text,Box::new(e)))?,
        "hasRelations": row.get::<_, bool>("has_relations")?,
        "createdAt": row.get::<_, String>("created_at")?,
        "updatedAt": row.get::<_, String>("updated_at")?,
    }))
}

/// Seeded shuffle weights: a given seed always gives the same order.
fn seed_weights(seed: &str) -> [i64; 7] {
    const MODULUS: u32 = 2_147_483_647;
    let mut hash: u32 = 0x811c_9dc5;
    for unit in seed.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let mut weights = [0; 7];
    for weight in &mut weights {
        hash ^= 0x9e37_79b9;
        hash = hash.wrapping_mul(0x0100_0193);
        *weight = i64::from(hash % (MODULUS - 1) + 1);
    }
    weights
}

/// The `limit` and `offset` of a file listing, each optional and checked.
fn page_window(query: &HashMap<String, String>) -> Result<(Option<i64>, Option<i64>)> {
    let number = |name: &str| -> Result<Option<i64>> {
        query
            .get(name)
            .map(|value| {
                value
                    .parse::<i64>()
                    .map_err(|_| Error::Invalid(format!("{name} must be a whole number.")))
            })
            .transpose()
    };
    let limit = number("limit")?;
    if limit.is_some_and(|limit| !(1..=MAX_PAGE).contains(&limit)) {
        return Err(Error::Invalid(format!(
            "limit must be from 1 through {MAX_PAGE}."
        )));
    }
    let offset = number("offset")?;
    if offset.is_some_and(|offset| offset < 0) {
        return Err(Error::Invalid("offset cannot be negative.".into()));
    }
    Ok((limit, offset))
}

/// Adds the listing's file, folder, media type and location filters to `conditions`.
fn narrow_files(
    query: &HashMap<String, String>,
    conditions: &mut Vec<String>,
    values: &mut Vec<rusqlite::types::Value>,
) -> Result<()> {
    let mut add = |condition: &str, value: &str| {
        conditions.push(condition.into());
        values.push(value.to_owned().into());
    };
    if let Some(file) = query.get("fileId") {
        add("f.id = ?", file);
    }
    if let Some(folder) = query.get("folderId") {
        add("f.folder_id = ?", folder);
    }
    match query.get("mediaType").map(String::as_str) {
        None => {}
        Some(kind @ ("IMAGE" | "VIDEO")) => add("f.media_type = ?", kind),
        Some(_) => return Err(Error::Invalid("mediaType must be IMAGE or VIDEO.".into())),
    }
    match query.get("location").map(String::as_str) {
        None => {}
        Some(location @ ("LOCAL" | "REMOTE")) => add("f.location_type = ?", location),
        Some(_) => return Err(Error::Invalid("location must be LOCAL or REMOTE.".into())),
    }
    Ok(())
}

/// The listing's ORDER BY and the values its placeholders take.
fn list_order(
    query: &HashMap<String, String>,
) -> Result<(&'static str, Vec<rusqlite::types::Value>)> {
    let mut order_values: Vec<rusqlite::types::Value> = Vec::new();
    let order = match query.get("sort").map(String::as_str) {
        None => "f.created_at DESC, f.id DESC",
        // `gallery_at` and `sha256` are the same on every device, so the order is too.
        Some("mtime_desc") => "f.gallery_at DESC, f.sha256 DESC, f.id DESC",
        Some("mtime_asc") => "f.gallery_at ASC, f.sha256 ASC, f.id ASC",
        // Ties break on who reached the star count first; files without stars keep newest-first order.
        Some("rated") => "COALESCE(v.score, 0) DESC, CASE WHEN v.last_vote_at IS NULL THEN 1 ELSE 0 END ASC, v.last_vote_at ASC, f.gallery_at DESC, f.sha256 DESC, f.id DESC",
        Some("random") => match query.get("seed").map(|seed| seed.trim()).filter(|seed| !seed.is_empty()) {
            Some(seed) => {
                order_values.extend(seed_weights(seed).map(rusqlite::types::Value::from));
                "((ifnull(unicode(substr(f.id, 1, 1)), 0) * ? + ifnull(unicode(substr(f.id, 2, 1)), 0) * ?
                   + ifnull(unicode(substr(f.id, 3, 1)), 0) * ? + ifnull(unicode(substr(f.id, 4, 1)), 0) * ?
                   + ifnull(unicode(substr(f.id, -1, 1)), 0) * ? + ifnull(unicode(substr(f.id, -2, 1)), 0) * ?
                   + ?) % 2147483647) ASC, f.id ASC"
            }
            None => "RANDOM()",
        },
        Some(_) => {
            return Err(Error::Invalid(
                "sort must be mtime_desc, mtime_asc, random or rated.".into(),
            ))
        }
    };
    Ok((order, order_values))
}

async fn list(
    State(database): State<Database>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    database.read(move |connection| {
    let (limit, offset) = page_window(&query)?;
    let mut conditions = vec![
        "f.folder_id IN (SELECT id FROM library_folders WHERE user_id = ?)".to_owned(),
        "f.sha256 NOT IN (SELECT sha256 FROM trash)".to_owned(),
    ];
    let mut values: Vec<rusqlite::types::Value> = vec![OWNER_ID.to_owned().into()];
    narrow_files(&query, &mut conditions, &mut values)?;
    let tags = crate::search::filter(connection,query.get("tags").map(String::as_str).unwrap_or(""))?;
    conditions.extend(tags.conditions);
    values.extend(tags.values);
    let mut all_values = tags.join_values;
    all_values.extend(values);
    let values = all_values;
    let joins = tags.joins;
    let filter = format!("WHERE {}", conditions.join(" AND "));
    let (order, order_values) = list_order(&query)?;
    // The page's ids come first: a sort computes the columns below for the rows OFFSET skips too.
    let page_sql = format!(
        "SELECT f.*, v.score AS vote_score,
           (SELECT json_group_array(provider) FROM favorite_items fav WHERE fav.user_id=(SELECT user_id FROM library_folders WHERE id=f.folder_id) AND fav.file_path=f.path) AS favorite_providers,
           f.location_type = 'REMOTE' AND EXISTS (SELECT 1 FROM favorite_items fav WHERE fav.user_id=(SELECT user_id FROM library_folders WHERE id=f.folder_id)
               AND fav.file_path=f.path AND lower(substr(replace(fav.file_url, '?', '#') || '#', 1, instr(replace(fav.file_url, '?', '#') || '#', '#') - 1)) LIKE '%.gif') AS provider_gif,
           strftime('%Y-%m-%dT%H:%M:%fZ', v.last_vote_at, '+1 day') AS next_vote_at,
           EXISTS (SELECT 1 FROM file_post_relations r WHERE r.file_id = f.id AND (r.parent_id IS NOT NULL OR r.has_children)) AS has_relations
         FROM (SELECT f.id FROM files f {joins} LEFT JOIN file_votes v ON v.file_id = f.id
               {filter} ORDER BY {order} LIMIT ? OFFSET ?) page
         CROSS JOIN files f ON f.id = page.id LEFT JOIN file_votes v ON v.file_id = f.id
         ORDER BY {order}"
    );
    let mut page_values = values.clone();
    page_values.extend(order_values.iter().cloned());
    page_values.push(limit.unwrap_or(-1).into());
    page_values.push(offset.unwrap_or(0).into());
    page_values.extend(order_values);
            let total: i64 = connection.query_row(
                &format!("SELECT count(*) FROM files f {joins} {filter}"),
                params_from_iter(values),
                |row| row.get(0),
            )?;
            let mut statement = connection.prepare(&page_sql)?;
            let mut files = statement
                .query_map(params_from_iter(page_values), file_json)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            crate::source_store::attach_runs(connection,&mut files)?;
            Ok(Json(json!({"files": files, "total": total})))
        })
        .await
}

pub(crate) fn file_exists(connection: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM files JOIN library_folders AS folders ON folders.id = files.folder_id WHERE files.id = ?1 AND folders.user_id = ?2)",
        params![id, OWNER_ID],
        |row| row.get(0),
    )?)
}

/// Gives the file a star (`value` 1) or takes one back (-1), at most once a day.
/// Stars are stored as the file's vote score in `file_votes`, the name synced devices share.
async fn star(
    State(database): State<Database>,
    Path(id): Path<String>,
    payload: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Response> {
    let delta = payload
        .ok()
        .and_then(|Json(body)| body.get("value").and_then(Value::as_i64))
        .filter(|value| *value == 1 || *value == -1)
        .ok_or_else(|| Error::Invalid("Send {\"value\": 1} or {\"value\": -1}.".into()))?;
    database
        .call(move |connection| {
            if !file_exists(connection, &id)? {
                return Ok(not_found("File"));
            }
            let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let current: Option<(i64, bool, String)> = transaction
                .query_row(
                    "SELECT score, last_vote_at > strftime('%Y-%m-%dT%H:%M:%fZ','now','-1 day'),
                       strftime('%Y-%m-%dT%H:%M:%fZ', last_vote_at, '+1 day') FROM file_votes WHERE file_id = ?1",
                    [&id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let score = current.as_ref().map_or(0, |current| current.0);
            let next = current.as_ref().map(|current| current.2.clone());
            // Taking a star from a file with none is never valid; the 24-hour cooldown is only about timing.
            let refusal = if delta == -1 && score == 0 {
                Some("This file has no star to take back.")
            } else if current.as_ref().is_some_and(|current| current.1) {
                Some("This file already got a star in the last 24 hours.")
            } else {
                None
            };
            if let Some(message) = refusal {
                return Ok((
                    StatusCode::CONFLICT,
                    Json(json!({"error": message, "stars": score, "nextStarAt": next})),
                )
                    .into_response());
            }
            let next: String = transaction.query_row(
                &format!(
                    "INSERT INTO file_votes (file_id, score, last_vote_at) VALUES (?1, ?2, {NOW})
                     ON CONFLICT(file_id) DO UPDATE SET score = excluded.score, last_vote_at = excluded.last_vote_at
                     RETURNING strftime('%Y-%m-%dT%H:%M:%fZ', last_vote_at, '+1 day')"
                ),
                params![id, score + delta],
                |row| row.get(0),
            )?;
            transaction.commit()?;
            Ok(Json(json!({"status": "ok", "stars": score + delta, "nextStarAt": next})).into_response())
        })
        .await
}

/// Moves the file to the trash on every device, or deletes it for good when the trash is off.
async fn remove(State(database): State<Database>, Path(id): Path<String>) -> Result<Response> {
    if !crate::originals::delete(&database, &id).await? {
        return Ok(not_found("File"));
    }
    Ok(Json(json!({"status": "deleted"})).into_response())
}

async fn thumbnail(
    State(database): State<Database>,
    Path(name): Path<String>,
    request: Request,
) -> Result<Response> {
    // Thumbnail names are hash prefixes plus a suffix; anything else could leave the directory.
    if name.starts_with('.')
        || !name.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '.'
        })
    {
        return Ok(not_found("Thumbnail"));
    }
    let path = database.library().thumbnails.join(&name);
    let stored = path.to_string_lossy().into_owned();
    let active = database.call(move |connection| {
        Ok(connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM files JOIN library_folders ON files.folder_id = library_folders.id WHERE files.thumb_path = ?1)",
            [stored], |row| row.get::<_, bool>(0),
        )?)
    }).await?;
    if !active {
        return Ok(not_found("Thumbnail"));
    }
    if request.uri().query() == Some("motion=1") {
        let Some(video) = media::cached_motion_name(&name) else {
            return Ok(not_found("Thumbnail"));
        };
        let video = database.library().thumbnails.join(video);
        if !tokio::fs::try_exists(&video).await? {
            // A failure is logged there and leaves the still poster: the video below is a 404.
            let _ = crate::originals::remote_motion(&database, &path, &video).await;
        }
        let mut response = ServeFile::new(video)
            .oneshot(request)
            .await
            .unwrap_or_else(|never| match never {})
            .map(Body::new);
        if response.status().is_success() {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                "private, max-age=31536000, immutable"
                    .parse()
                    .expect("static cache header"),
            );
        }
        return Ok(response);
    }
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mime = if name.ends_with(".webp") {
                "image/webp"
            } else {
                "image/jpeg"
            };
            // The name holds the file hash and the thumbnail rule, so the bytes never change.
            Ok((
                [
                    (header::CONTENT_TYPE, mime),
                    (
                        header::CACHE_CONTROL,
                        "private, max-age=31536000, immutable",
                    ),
                ],
                bytes,
            )
                .into_response())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(not_found("Thumbnail")),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
