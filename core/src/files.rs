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

async fn list(
    State(database): State<Database>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    database.read(move |connection| {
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
    let mut conditions = vec![
        "f.folder_id IN (SELECT id FROM library_folders WHERE user_id = ?)".to_owned(),
        "f.sha256 NOT IN (SELECT sha256 FROM trash)".to_owned(),
    ];
    let mut values: Vec<rusqlite::types::Value> = vec![OWNER_ID.to_owned().into()];
    if let Some(file) = query.get("fileId") {
        conditions.push("f.id = ?".into());
        values.push(file.clone().into());
    }
    if let Some(folder) = query.get("folderId") {
        conditions.push("f.folder_id = ?".into());
        values.push(folder.clone().into());
    }
    match query.get("mediaType").map(String::as_str) {
        None => {}
        Some(kind @ ("IMAGE" | "VIDEO")) => {
            conditions.push("f.media_type = ?".into());
            values.push(kind.to_owned().into());
        }
        Some(_) => return Err(Error::Invalid("mediaType must be IMAGE or VIDEO.".into())),
    }
    match query.get("location").map(String::as_str) {
        None => {}
        Some(location @ ("LOCAL" | "REMOTE")) => {
            conditions.push("f.location_type = ?".into());
            values.push(location.to_owned().into());
        }
        Some(_) => return Err(Error::Invalid("location must be LOCAL or REMOTE.".into())),
    }
    let tags = crate::search::filter(connection,query.get("tags").map(String::as_str).unwrap_or(""))?;
    conditions.extend(tags.conditions);
    values.extend(tags.values);
    let mut all_values = tags.join_values;
    all_values.extend(values);
    let values = all_values;
    let joins = tags.joins;
    let filter = format!("WHERE {}", conditions.join(" AND "));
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

/// Remembers whether a post has relatives, so a page of the Gallery knows without asking
/// the site per tile. A post from a page that does not say, like a favorites page read
/// as HTML, leaves what is known. An unchanged answer writes nothing, so it does not sync.
pub(crate) fn save_relations(
    connection: &rusqlite::Connection,
    file_id: &str,
    provider: &str,
    remote_id: &str,
    post: &Value,
) -> rusqlite::Result<()> {
    let Some(children) = post.get("hasChildren").and_then(Value::as_bool) else {
        return Ok(());
    };
    connection.execute(
        &format!(
            "INSERT INTO file_post_relations (file_id, source, remote_id, parent_id, has_children, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, {NOW})
             ON CONFLICT(file_id, source) DO UPDATE SET remote_id = excluded.remote_id, parent_id = excluded.parent_id,
               has_children = excluded.has_children, updated_at = excluded.updated_at
             WHERE remote_id IS NOT excluded.remote_id OR parent_id IS NOT excluded.parent_id OR has_children IS NOT excluded.has_children"
        ),
        rusqlite::params![file_id, provider, remote_id, post["parentId"].as_str(), children],
    )?;
    Ok(())
}

/// The parent/child group of the first post this file was saved from that has one.
async fn relations(State(database): State<Database>, Path(id): Path<String>) -> Result<Response> {
    let sites = crate::boorus::sites(&database).await?;
    related_posts(
        &database,
        id,
        &sites,
        &crate::booru_http::Transport::default(),
    )
    .await
}

/// The booru posts a file was saved from, or `None` when the file does not exist.
async fn saved_posts(database: &Database, id: String) -> Result<Option<Vec<(String, String)>>> {
    database
        .call(move |connection| {
            if !file_exists(connection, &id)? {
                return Ok(None);
            }
            let mut statement = connection.prepare(
                "SELECT fav.provider, fav.remote_id FROM favorite_items fav
                 JOIN files f ON f.path = fav.file_path WHERE f.id = ?1
                 ORDER BY fav.created_at, fav.remote_id",
            )?;
            let rows = statement
                .query_map([&id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Some(rows))
        })
        .await
}

/// The site a saved post is on. Opening a file must not contact a site the person turned off.
fn enabled_site<'a>(
    sites: &'a [crate::boorus::Site],
    provider: &str,
) -> Option<&'a crate::boorus::Site> {
    sites
        .iter()
        .find(|site| site.enabled && crate::booru_favorites::provider(site) == provider)
}

async fn related_posts(
    database: &Database,
    id: String,
    sites: &[crate::boorus::Site],
    transport: &crate::booru_http::Transport,
) -> Result<Response> {
    let saved = saved_posts(database, id.clone()).await?;
    let Some(saved) = saved else {
        return Ok(not_found("File"));
    };
    // One booru being down must not hide a group another favorite can still show.
    let mut failure = None;
    for (provider, remote_id) in saved {
        let Some(site) = enabled_site(sites, &provider) else {
            continue;
        };
        // A site without groups would only cost a request, which on a browser-read site waits in a queue.
        if !crate::explore::has_groups(site) {
            continue;
        }
        match group_of(database, transport, site, &id, &remote_id).await {
            Ok(posts) if posts.is_empty() => {}
            Ok(posts) => return Ok(Json(json!({"posts": posts})).into_response()),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(Json(json!({"posts": []})).into_response()),
    }
}

async fn group_of(
    database: &Database,
    transport: &crate::booru_http::Transport,
    site: &crate::boorus::Site,
    file_id: &str,
    remote_id: &str,
) -> Result<Vec<Value>> {
    let Some(post) = crate::explore::cached_post(database, transport, site, remote_id).await?
    else {
        return Ok(Vec::new());
    };
    let (file, provider, id, answer) = (
        file_id.to_owned(),
        crate::booru_favorites::provider(site),
        remote_id.to_owned(),
        post.clone(),
    );
    database
        .call(move |c| Ok(save_relations(c, &file, &provider, &id, &answer)?))
        .await?;
    let parent = post["parentId"].as_str().map(str::to_owned);
    let children = post["hasChildren"].as_bool().unwrap_or(false);
    crate::explore::group(database, transport, site, remote_id, parent, children).await
}
/// The pools of the first post this file was saved from that is in one.
async fn pools(State(database): State<Database>, Path(id): Path<String>) -> Result<Response> {
    let sites = crate::boorus::sites(&database).await?;
    file_pools(
        &database,
        id,
        &sites,
        &crate::booru_http::Transport::default(),
    )
    .await
}

async fn file_pools(
    database: &Database,
    id: String,
    sites: &[crate::boorus::Site],
    transport: &crate::booru_http::Transport,
) -> Result<Response> {
    let Some(saved) = saved_posts(database, id).await? else {
        return Ok(not_found("File"));
    };
    // One booru being down must not hide a pool another favorite can still show.
    let mut failure = None;
    for (provider, remote_id) in saved {
        let Some(site) = enabled_site(sites, &provider) else {
            continue;
        };
        match crate::explore::cached_pool_navigators(database, transport, site, &remote_id, None)
            .await
        {
            Ok(pools) if pools.is_empty() => {}
            Ok(pools) => return Ok(Json(json!({"pools": pools})).into_response()),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(Json(json!({"pools": []})).into_response()),
    }
}
/// The comments of every post this file was saved from, by site, without the posts that have none.
async fn comments(State(database): State<Database>, Path(id): Path<String>) -> Result<Response> {
    let sites = crate::boorus::sites(&database).await?;
    file_comments(
        &database,
        id,
        &sites,
        &crate::booru_http::Transport::default(),
    )
    .await
}

async fn file_comments(
    database: &Database,
    id: String,
    sites: &[crate::boorus::Site],
    transport: &crate::booru_http::Transport,
) -> Result<Response> {
    let Some(saved) = saved_posts(database, id).await? else {
        return Ok(not_found("File"));
    };
    let mut supported = false;
    let mut sources = Vec::new();
    // One booru being down must not hide the comments another favorite can still show.
    let mut failure = None;
    for (provider, remote_id) in saved {
        let Some(site) = enabled_site(sites, &provider)
            .filter(|site| crate::post_comments::supported(&site.engine))
        else {
            continue;
        };
        supported = true;
        match crate::explore::cached_comments(database, transport, site, &remote_id).await {
            Ok(comments) if comments.is_empty() => {}
            Ok(comments) => sources.push(json!({
                "siteName": site.name,
                "sourceUrl": crate::booru_engines::post_url(site, &remote_id)?,
                "comments": comments,
            })),
            // A post removed from the site has no comments; the file is still here.
            Err(error) if crate::booru_http::is_not_found(&error) => {}
            Err(error) => {
                eprintln!(
                    "Cannot read the comments of post {remote_id} on {}: {error}",
                    site.name
                );
                failure = failure.or(Some(error));
            }
        }
    }
    match failure {
        Some(error) if sources.is_empty() => Err(error),
        _ => Ok(Json(json!({"supported": supported, "sources": sources})).into_response()),
    }
}
/// What the booru said about the first post this file was saved from, as stored at sync time.
async fn site_info(State(database): State<Database>, Path(id): Path<String>) -> Result<Response> {
    database
        .call(move |c| {
            if !file_exists(c, &id)? {
                return Ok(not_found("File"));
            }
            let stored: Option<String> = c
                .query_row(
                    "SELECT fav.site_info FROM favorite_items fav JOIN files f ON f.path = fav.file_path
                     WHERE f.id = ?1 AND fav.site_info IS NOT NULL
                     ORDER BY fav.created_at, fav.remote_id LIMIT 1",
                    [&id],
                    |row| row.get(0),
                )
                .optional()?;
            let info = stored
                .map(|text| serde_json::from_str::<Value>(&text))
                .transpose()
                .map_err(|_| crate::Error::Storage("The saved site info is damaged.".into()))?;
            Ok(Json(json!({ "info": info })).into_response())
        })
        .await
}
async fn source_text(State(database): State<Database>, Path(id): Path<String>) -> Result<Response> {
    let sites = crate::boorus::sites(&database).await?;
    file_source_text(
        &database,
        id,
        &sites,
        &crate::booru_http::Transport::default(),
    )
    .await
}

async fn file_source_text(
    database: &Database,
    id: String,
    sites: &[crate::boorus::Site],
    transport: &crate::booru_http::Transport,
) -> Result<Response> {
    let Some(saved) = saved_posts(database, id).await? else {
        return Ok(not_found("File"));
    };
    let mut sources = Vec::new();
    // One booru being down must not hide the text another favorite can still show.
    let mut failure = None;
    for (provider, remote_id) in saved {
        let Some(site) = enabled_site(sites, &provider) else {
            continue;
        };
        match crate::explore::cached_post_text(database, transport, site, &remote_id).await {
            Ok(text) => {
                let filled = |key: &str| !matches!(text[key].as_str(), None | Some(""));
                if filled("title") || filled("description") {
                    sources.push(json!({
                        "siteName": site.name,
                        "sourceUrl": crate::booru_engines::post_url(site, &remote_id)?,
                        "title": text["title"],
                        "description": text["description"],
                    }));
                }
            }
            // A post removed from the site has no text; the file is still here.
            Err(error) if crate::booru_http::is_not_found(&error) => {}
            Err(error) => {
                eprintln!(
                    "Cannot read the text of post {remote_id} on {}: {error}",
                    site.name
                );
                failure = failure.or(Some(error));
            }
        }
    }
    match failure {
        Some(error) if sources.is_empty() => Err(error),
        _ => Ok(Json(json!({ "sources": sources })).into_response()),
    }
}
async fn folders(State(database): State<Database>) -> Result<Json<Value>> {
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
/// of sites it does not have (a record whose file is here). Records of files deleted here are kept
/// in case the file comes back, and do not count.
pub(crate) const WAITING_BY_CAUSE: &str = "
    WITH waiting AS (
        SELECT kind, CASE
            WHEN kind = 'favorite' THEN json_extract(data, '$.sha256')
            WHEN kind IN ('file', 'suppression', 'vote', 'source', 'read_file', 'opened_file', 'tag', 'relation')
                THEN substr(record_key, 3, 64)
        END AS sha
        FROM sync_records WHERE applied = 0
    ), placed AS (
        SELECT kind, sha,
            sha IN (SELECT sha256 FROM trash) OR EXISTS (SELECT 1 FROM sync_records removed
                WHERE removed.kind = 'file' AND removed.record_key = json_array(waiting.sha)
                  AND removed.applied = 3) AS deleted,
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
async fn version(State(database): State<Database>) -> Json<Value> {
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

async fn add_folder(State(database): State<Database>) -> Error {
    Error::Invalid(format!(
        "GoonCave keeps your library in {}. Create a subfolder there to add a folder.",
        database.library().root.display()
    ))
}

async fn remove_folder(State(database): State<Database>) -> Error {
    Error::Invalid(format!(
        "Folders follow the subfolders of {}. Move or delete the subfolder there to remove it.",
        database.library().root.display()
    ))
}

fn upload_name(name: Option<&str>) -> Option<String> {
    let name = FsPath::new(name?.trim()).file_name()?.to_str()?;
    (name != "." && name != "..").then(|| name.to_owned())
}

/// Creates `name` in `folder`, or `stem (2).ext`, `stem (3).ext`… when that name is taken.
/// Returns the open file, the name it got and its path.
async fn create_free(
    folder: &FsPath,
    name: &str,
) -> std::io::Result<(tokio::fs::File, String, PathBuf)> {
    let path = FsPath::new(name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let extension = path.extension().and_then(|extension| extension.to_str());
    let mut candidate = name.to_owned();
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
                let mut cut = MAX_NAME_BYTES.saturating_sub(suffix.len()).min(stem.len());
                while !stem.is_char_boundary(cut) {
                    cut -= 1;
                }
                candidate = format!("{}{suffix}", &stem[..cut]);
            }
            Err(error) => return Err(error),
        }
    }
}

async fn upload(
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
                let _ = tokio::fs::remove_file(&target).await;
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
fn upload_kind(target: &FsPath) -> std::result::Result<media::MediaKind, &'static str> {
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
                let _ = tokio::fs::remove_file(&target).await;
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
async fn import_upload(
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
    if let Err(error) = tokio::fs::remove_file(target).await {
        eprintln!(
            "Cannot remove rejected upload {}: {error}",
            target.display()
        );
    }
    Err(reason)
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

fn read_scope(value: Option<&Value>) -> Result<&'static str> {
    match value.and_then(Value::as_str) {
        Some("file") => Ok("file"),
        Some("post") => Ok("post"),
        Some("opened") => Ok("opened"),
        _ => Err(Error::Invalid("scope must be file, post or opened.".into())),
    }
}

async fn mark_read(
    State(database): State<Database>,
    payload: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(body) =
        payload.map_err(|_| Error::Invalid("Send a JSON body with scope and keys.".into()))?;
    let scope = read_scope(body.get("scope"))?;
    let keys: Vec<String> = body
        .get("keys")
        .and_then(Value::as_array)
        .filter(|keys| (1..=MAX_READ_KEYS).contains(&keys.len()))
        .and_then(|keys| {
            keys.iter()
                .map(|key| key.as_str().filter(|key| (1..=MAX_READ_KEY_LENGTH).contains(&key.len())).map(str::to_owned))
                .collect()
        })
        .ok_or_else(|| Error::Invalid(format!("keys must hold 1 through {MAX_READ_KEYS} strings of 1 through {MAX_READ_KEY_LENGTH} characters.")))?;
    // Explore sends the posts it marked, so History can show them again.
    let posts = match body.get("posts") {
        None | Some(Value::Null) => None,
        Some(Value::Object(posts)) if scope == "post" => Some(posts.clone()),
        Some(_) => {
            return Err(Error::Invalid(
                "posts must map post keys to the posts.".into(),
            ))
        }
    };
    let media_key = match posts {
        Some(_) => Some(crate::explore::media_key(&database).await?),
        None => None,
    };
    database
        .call(move |connection| {
            let transaction = connection.transaction()?;
            let mut unique = keys;
            unique.sort();
            unique.dedup();
            let mut unusable = 0;
            for key in &unique {
                let post = posts.as_ref().and_then(|posts| posts.get(key)).and_then(|post| {
                    let (site, remote) = key.split_once(':')?;
                    let kept = crate::read_history::snapshot(media_key.as_deref()?, site, remote, post);
                    if kept.is_none() {
                        unusable += 1;
                    }
                    kept
                });
                transaction.execute(
                    &format!("INSERT INTO read_marks (scope, item_key, user_id, read_at, post) VALUES (?1, ?2, ?3, {NOW}, ?4)
                     ON CONFLICT(scope, item_key, user_id) DO UPDATE SET read_at = excluded.read_at,
                       post = COALESCE(excluded.post, read_marks.post)"),
                    params![scope, key, OWNER_ID, post],
                )?;
            }
            if unusable > 0 {
                eprintln!("Read marks: kept {unusable} post(s) out of History; their copy was not a post of that key.");
            }
            transaction.commit()?;
            Ok(Json(json!({"marked": unique.len()})))
        })
        .await
}

async fn clear_read(
    State(database): State<Database>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let scope = read_scope(
        query
            .get("scope")
            .map(|scope| Value::from(scope.as_str()))
            .as_ref(),
    )?;
    database
        .call(move |connection| {
            let cleared = connection.execute(
                "DELETE FROM read_marks WHERE scope = ?1 AND user_id = ?2",
                params![scope, OWNER_ID],
            )?;
            Ok(Json(json!({"cleared": cleared})))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_slow_file_search_does_not_hold_up_tag_suggestions() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let (started, running) = tokio::sync::oneshot::channel();
        // Holds the reading connection, so a search that uses it has to wait.
        let slow = tokio::spawn({
            let db = db.clone();
            async move {
                db.read(move |_| {
                    started.send(()).unwrap();
                    finished.recv().unwrap();
                    Ok(())
                })
                .await
            }
        });
        running.await.unwrap();
        let search = tokio::spawn(list(State(db.clone()), Query(HashMap::new())));
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !search.is_finished(),
            "the file search took the main connection"
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), db.call(|_| Ok(())))
            .await
            .expect("a suggestion waited for the file search")
            .unwrap();
        finish.send(()).unwrap();
        slow.await.unwrap().unwrap();
        let _ = search.await.unwrap().unwrap();
    }

    #[test]
    fn seed_weights_are_stable() {
        // Pinned values: changing them reorders every saved shuffle seed.
        assert_eq!(
            seed_weights("abc"),
            [791922743, 962823198, 248203565, 1375763090, 815402499, 907246436, 145783305]
        );
        assert_eq!(
            seed_weights("é1"),
            [1415252771, 1136159234, 3934891, 1560683460, 1085369873, 68637976, 1285968583]
        );
    }

    #[tokio::test]
    async fn the_list_says_which_files_have_relatives_and_a_silent_page_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('child', 'd', '/library/a.png', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('parent', 'd', '/library/b.png', 1, {NOW}, 'b', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('lone', 'd', '/library/c.png', 1, {NOW}, 'c', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('unknown', 'd', '/library/d.png', 1, {NOW}, 'd', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                "))?;
                save_relations(c, "child", "site", "1", &json!({"parentId": "9", "hasChildren": false}))?;
                save_relations(c, "parent", "site", "2", &json!({"parentId": null, "hasChildren": true}))?;
                save_relations(c, "lone", "site", "3", &json!({"parentId": null, "hasChildren": false}))?;
                save_relations(c, "child", "site", "1", &json!({"remoteId": "1"}))?;
                Ok(())
            })
            .await
            .unwrap();
        let Json(page) = list(State(database), Query(HashMap::new())).await.unwrap();
        let has = |id: &str| {
            page["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|file| file["id"] == id)
                .unwrap()["hasRelations"]
                .clone()
        };
        assert_eq!(
            [has("child"), has("parent"), has("lone"), has("unknown")],
            [json!(true), json!(true), json!(false), json!(false)]
        );
    }

    #[tokio::test]
    async fn the_list_narrows_to_files_on_this_device() {
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('here', 'd', '/library/a.png', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('away', 'd', '/library/b.png', 1, {NOW}, 'b', 'IMAGE', 'REMOTE', {NOW}, {NOW});
                "))?;
                Ok(())
            })
            .await
            .unwrap();
        let ask = |location: &str| {
            Query(HashMap::from([(
                "location".to_owned(),
                location.to_owned(),
            )]))
        };
        let Json(page) = list(State(database.clone()), ask("LOCAL")).await.unwrap();
        assert_eq!(page["total"], 1);
        assert_eq!(page["files"][0]["id"], "here");
        assert!(list(State(database), ask("ELSEWHERE")).await.is_err());
    }

    #[tokio::test]
    async fn waiting_records_are_counted_by_what_they_wait_for() {
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let here = "a".repeat(64);
        let gone = "b".repeat(64);
        let away = "c".repeat(64);
        let binned = "d".repeat(64);
        let removed = "e".repeat(64);
        let counts = database
            .call(move |c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.png', 1, {NOW}, '{here}', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('g', 'd', '/library/d.png', 1, {NOW}, '{binned}', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO trash (sha256, trashed_at) VALUES ('{gone}', {NOW}), ('{binned}', {NOW});
                    INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
                      ('tag', '[\"{gone}\",\"wolf\",\"E621\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{binned}\",\"wolf\",\"url:https://e6ai.net\"]', '{{}}', {NOW}, 0),
                      ('vote', '[\"{gone}\"]', '{{}}', {NOW}, 0),
                      ('file', '[\"{removed}\"]', '{{}}', {NOW}, 3),
                      ('vote', '[\"{removed}\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{away}\",\"wolf\",\"E621\"]', '{{}}', {NOW}, 0),
                      ('favorite', '[\"url:https://e6ai.net\",\"1\"]', '{{\"sha256\":\"{away}\"}}', {NOW}, 0),
                      ('tag', '[\"{here}\",\"wolf\",\"url:https://e6ai.net\"]', '{{}}', {NOW}, 0),
                      ('read_post', '[\"url:https://e6ai.net\",\"1\"]', '{{}}', {NOW}, 0),
                      ('favorite_choice', '[\"url:https://e6ai.net\",\"1\"]', '{{}}', {NOW}, 0),
                      ('setting', '[\"newer.setting\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{here}\",\"fur\",\"E621\"]', '{{}}', {NOW}, 1);
                "))?;
                Ok(c.query_row(WAITING_BY_CAUSE, [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
                })?)
            })
            .await
            .unwrap();
        assert_eq!(
            counts,
            (6, 2, 3),
            "total without deleted files, missing files, missing sites"
        );
    }

    #[test]
    fn upload_names_cannot_leave_the_folder() {
        assert_eq!(
            upload_name(Some("../../etc/passwd.jpg")).as_deref(),
            Some("passwd.jpg")
        );
        assert_eq!(upload_name(Some("..")), None);
        assert_eq!(upload_name(Some("  ")), None);
    }

    #[tokio::test]
    async fn a_taken_name_gets_a_number_and_a_long_one_is_shortened_to_fit() {
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        library::scan(&database).await.unwrap();
        let root = database.library().root.clone();
        let long = format!("{}a.txt", "é".repeat(125));
        assert_eq!(long.len(), MAX_NAME_BYTES);
        std::fs::write(root.join("Video.mov"), "already here").unwrap();
        std::fs::write(root.join(&long), "already here").unwrap();

        let (_, name, _) = create_free(&root, "Video.mov").await.unwrap();
        assert_eq!(name, "Video (2).mov");
        let (_, name, _) = create_free(&root, "Video.mov").await.unwrap();
        assert_eq!(name, "Video (3).mov");
        let (_, name, path) = create_free(&root, &long).await.unwrap();
        assert!(
            name.len() <= MAX_NAME_BYTES && name.ends_with(" (2).txt"),
            "{name}"
        );
        assert!(path.is_file());
        assert_eq!(
            std::fs::read_to_string(root.join("Video.mov")).unwrap(),
            "already here"
        );
    }

    #[tokio::test]
    async fn dropped_folders_and_unsupported_files_are_refused_without_copying() {
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(outside.join("album.png")).unwrap();
        std::fs::write(outside.join("notes.txt"), "hi").unwrap();
        let paths = vec![outside.join("album.png"), outside.join("notes.txt")];
        assert!(
            import_paths(&database, paths.clone()).await.is_err(),
            "no folder rows before the first scan"
        );
        library::scan(&database).await.unwrap();
        let result = import_paths(&database, paths).await.unwrap();
        assert_eq!(result["uploaded"], json!([]));
        let reasons: Vec<_> = result["rejected"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["reason"].as_str().unwrap())
            .collect();
        assert_eq!(
            reasons,
            [
                "Only files can be added, not folders",
                "Unsupported file type"
            ]
        );
        assert!(!database.library().root.join("album.png").exists());
        assert!(!database.library().root.join("notes.txt").exists());
    }

    #[tokio::test]
    async fn opening_a_file_asks_e621_for_each_thing_once() {
        use axum::{extract::Request, response::IntoResponse, routing::any, Router};
        use std::sync::{Arc, Mutex};
        let post = |id: u32, parent: Option<u32>, children: bool| {
            json!({"id": id, "description": "Fake text", "pools": [3],
                   "file": {"url": format!("https://cdn.example.com/{id}.jpg"), "width": 10, "height": 10, "ext": "jpg"},
                   "preview": {"url": format!("https://cdn.example.com/{id}.jpg")}, "score": {"total": 1}, "tags": {"general": ["x"]},
                   "relationships": {"parent_id": parent, "has_children": children}})
        };
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let app = Router::new().fallback(any(move |request: Request| {
            let log = log.clone();
            async move {
                let path = request.uri().path().to_owned();
                let query = request.uri().query().unwrap_or("").to_owned();
                log.lock().unwrap().push(format!("{path}?{query}"));
                // Long enough for the three requests of a detail view to overlap, as they do in the app.
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                match path.as_str() {
                    "/posts/101.json" => {
                        axum::Json(json!({"post": post(101, Some(100), false)})).into_response()
                    }
                    "/pools/3.json" => {
                        axum::Json(json!({"id": 3, "name": "Comic", "post_ids": [100, 101]}))
                            .into_response()
                    }
                    _ => {
                        let mut posts = vec![post(101, Some(100), false)];
                        if query.contains("id%3A100") {
                            posts.insert(0, post(100, None, true));
                        }
                        axum::Json(json!({"posts": posts})).into_response()
                    }
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let sites = vec![crate::boorus::Site {
            id: "e621-test".into(),
            name: "e621".into(),
            engine: "e621".into(),
            base,
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        }];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        let (text, group, pools) = tokio::join!(
            file_source_text(&database, "f".into(), &sites, &transport),
            related_posts(&database, "f".into(), &sites, &transport),
            file_pools(&database, "f".into(), &sites, &transport),
        );
        let read = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        assert_eq!(
            read(text.unwrap()).await["sources"][0]["description"],
            "Fake text"
        );
        assert_eq!(read(group.unwrap()).await["posts"][0]["remoteId"], "100");
        let relation = database
            .call(|c| {
                Ok(c.query_row(
                    "SELECT source, remote_id, parent_id FROM file_post_relations WHERE file_id = 'f'",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(relation, ("e621-test".into(), "101".into(), "100".into()));
        assert_eq!(read(pools.unwrap()).await["pools"][0]["position"], 2);
        let asked = asked.lock().unwrap();
        assert_eq!(
            asked.len(),
            3,
            "one post read, one group search, one pool: {asked:?}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_file_saved_from_a_post_with_a_parent_lists_the_whole_group() {
        use axum::{extract::Request, response::IntoResponse, routing::any, Router};
        let post = |id: u32, parent: Option<u32>, children: bool| {
            json!({"id": id, "file": {"url": format!("https://cdn.example.com/{id}.jpg"), "width": 10, "height": 10, "ext": "jpg"},
                   "preview": {"url": format!("https://cdn.example.com/{id}.jpg")}, "score": {"total": 1}, "tags": {"general": ["x"]},
                   "relationships": {"parent_id": parent, "has_children": children}})
        };
        let app = Router::new().fallback(any(move |request: Request| async move {
            if request.uri().path() == "/posts/101.json" {
                return axum::Json(json!({"post": post(101, Some(100), false)})).into_response();
            }
            let query = request.uri().query().unwrap_or("").to_owned();
            let posts = if query.contains("parent%3A100") || query.contains("parent:100") {
                vec![
                    post(100, None, true),
                    post(101, Some(100), false),
                    post(102, Some(100), false),
                ]
            } else {
                vec![]
            };
            axum::Json(json!({"posts": posts})).into_response()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let sites = vec![crate::boorus::Site {
            id: "e621-test".into(),
            name: "e621".into(),
            engine: "e621".into(),
            base,
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        }];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        let ask = |id: &'static str| {
            let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
            async move {
                let response = related_posts(&database, id.into(), &sites, &transport)
                    .await
                    .unwrap();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                ((), serde_json::from_slice::<Value>(&bytes).unwrap())
            }
        };
        let (_, body) = ask("f").await;
        let ids: Vec<_> = body["posts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["remoteId"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["100", "101", "102"],
            "the parent comes first, then its children"
        );
        assert_eq!(body["posts"][1]["isCurrent"], true);
        assert_eq!(body["posts"][0]["isParent"], true);
        let (_, body) = ask("lonely").await;
        assert_eq!(
            body["posts"],
            json!([]),
            "a file saved from no post has no group"
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_file_saved_from_a_post_in_a_pool_lists_the_pool_and_its_neighbours() {
        use axum::{extract::Request, response::IntoResponse, routing::any, Router};
        let app = Router::new().fallback(any(move |request: Request| async move {
            if request.uri().path() == "/pools/3.json" {
                return axum::Json(json!({"id": 3, "name": "My_comic", "post_ids": [100, 101, 102]})).into_response();
            }
            if request.uri().path() == "/posts/101.json" {
                return axum::Json(json!({"post": {"id": 101, "file": {"url": "https://cdn.example.com/101.jpg", "width": 10, "height": 10, "ext": "jpg"},
                    "preview": {"url": "https://cdn.example.com/101.jpg"}, "score": {"total": 1}, "tags": {"general": ["x"]},
                    "pools": [3], "relationships": {"parent_id": null, "has_children": false}}})).into_response();
            }
            axum::Json(json!({"posts": []})).into_response()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let sites = vec![crate::boorus::Site {
            id: "e621-test".into(),
            name: "e621".into(),
            engine: "e621".into(),
            base,
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        }];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        let ask = |id: &'static str| {
            let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
            async move {
                let response = file_pools(&database, id.into(), &sites, &transport)
                    .await
                    .unwrap();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            }
        };
        let body = ask("f").await;
        let pool = &body["pools"][0];
        assert_eq!(pool["name"], "My comic");
        assert_eq!(pool["position"], 2);
        assert_eq!(pool["postCount"], 3);
        assert_eq!(pool["prevId"], "100");
        assert_eq!(pool["nextId"], "102");
        assert_eq!(
            ask("lonely").await["pools"],
            json!([]),
            "a file saved from no post is in no pool"
        );
        server.abort();
    }

    #[tokio::test]
    async fn opening_a_file_asks_a_turned_off_site_for_no_group_or_pool() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let app = Router::new().fallback(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { Json(json!({"posts": []})) }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'off', '101', '/library/a.jpg', 'x', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let sites = [crate::boorus::Site {
            id: "off".into(),
            name: "Off".into(),
            engine: "e621".into(),
            base,
            username: None,
            key: None,
            cookie: None,
            enabled: false,
            public: Value::Null,
        }];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        for response in [
            related_posts(&database, "f".into(), &sites, &transport).await,
            file_pools(&database, "f".into(), &sites, &transport).await,
        ] {
            assert_eq!(response.unwrap().status(), StatusCode::OK);
        }
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        server.abort();
    }

    #[tokio::test]
    async fn a_file_shows_the_text_of_the_posts_it_was_saved_from() {
        use axum::{
            extract::Request, http::StatusCode, response::IntoResponse, routing::any, Router,
        };
        let app = Router::new().fallback(any(|request: Request| async move {
            match request.uri().path() {
                "/posts/101.json" => {
                    axum::Json(json!({"post": {"description": "[b]Fake text[/b]"}})).into_response()
                }
                "/posts/102.json" => {
                    axum::Json(json!({"post": {"description": ""}})).into_response()
                }
                "/posts/103.json" => StatusCode::NOT_FOUND.into_response(),
                "/secret.json" => axum::Json(json!({"post": {"description": "Not for this file"}}))
                    .into_response(),
                _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('text', 'd', '/library/a.jpg', 1, {NOW}, 'sha1', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('blank', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('down', 'd', '/library/c.jpg', 1, {NOW}, 'sha3', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('off', 'd', '/library/d.jpg', 1, {NOW}, 'sha4', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/e.jpg', 1, {NOW}, 'sha5', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('gone', 'd', '/library/f.jpg', 1, {NOW}, 'sha6', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('forged', 'd', '/library/g.jpg', 1, {NOW}, 'sha7', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at) VALUES
                      ('{OWNER_ID}', 'on', '999', '/library/a.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '101', '/library/a.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '102', '/library/b.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '998', '/library/c.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'disabled', '101', '/library/d.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '103', '/library/f.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '../secret', '/library/g.jpg', 'x', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let site = |id: &str, enabled| crate::boorus::Site {
            id: id.into(),
            name: "Booru".into(),
            engine: "e621".into(),
            base: base.clone(),
            username: None,
            key: None,
            cookie: None,
            enabled,
            public: Value::Null,
        };
        let sites = vec![site("on", true), site("disabled", false)];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        let ask = |id: &'static str| {
            let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
            async move { file_source_text(&database, id.into(), &sites, &transport).await }
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        assert_eq!(
            body(ask("text").await.unwrap()).await["sources"],
            json!([{
                "siteName": "Booru",
                "sourceUrl": format!("{base}/posts/101"),
                "title": null,
                "description": "**Fake text**"
            }]),
            "a booru that fails does not hide the text another post has"
        );
        for id in ["blank", "off", "lonely", "gone"] {
            assert_eq!(
                body(ask(id).await.unwrap()).await["sources"],
                json!([]),
                "{id} has no text to show"
            );
        }
        assert!(ask("down").await.is_err(), "no answer is not an empty text");
        assert!(
            ask("forged").await.is_err(),
            "an id from the sync folder must not choose the address"
        );
        assert_eq!(
            ask("missing").await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_file_lists_the_comments_of_the_post_it_was_saved_from() {
        use axum::{response::IntoResponse, routing::any, Router};
        let app = Router::new().fallback(any(|| async {
            axum::Json(
                json!([{"id": 4, "creator_name": "fan", "body": "[b]nice[/b]", "score": 2,
                "created_at": "2026-01-01T00:00:00Z"}]),
            )
            .into_response()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let sites = vec![crate::boorus::Site {
            id: "e621-test".into(),
            name: "e621".into(),
            engine: "e621".into(),
            base,
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        }];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        let ask = |id: &'static str| {
            let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
            async move {
                let response = file_comments(&database, id.into(), &sites, &transport)
                    .await
                    .unwrap();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            }
        };
        let body = ask("f").await;
        assert_eq!(body["supported"], true);
        assert_eq!(body["sources"][0]["siteName"], "e621");
        assert_eq!(body["sources"][0]["comments"][0]["author"], "fan");
        assert_eq!(body["sources"][0]["comments"][0]["body"], "**nice**");
        assert_eq!(ask("lonely").await["supported"], false);
        server.abort();
    }

    #[tokio::test]
    async fn a_file_saved_from_several_posts_lists_comments_by_site() {
        use axum::{http::StatusCode, http::Uri, response::IntoResponse, routing::any, Router};
        // The post id says what the mock answers: 1xx has a comment, 2xx none, 3xx is an error.
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let app = Router::new().fallback(any(move |uri: Uri| {
            let seen = seen.clone();
            async move {
                let post = uri
                    .query()
                    .unwrap_or_default()
                    .rsplit("post_id%5D=")
                    .next()
                    .unwrap_or_default();
                let post = post.split('&').next().unwrap_or_default().to_owned();
                seen.lock().unwrap().push(post.clone());
                match post.as_bytes().first() {
                    Some(b'1') => axum::Json(
                        json!([{"id": 1, "creator_name": format!("fan of {post}"), "body": "hi"}]),
                    )
                    .into_response(),
                    Some(b'2') => axum::Json(json!([])).into_response(),
                    _ => StatusCode::FORBIDDEN.into_response(),
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at) VALUES
                      ('both', 'd', '/library/a.jpg', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('first-empty', 'd', '/library/b.jpg', 1, {NOW}, 'b', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('one-down', 'd', '/library/c.jpg', 1, {NOW}, 'c', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('empty-and-down', 'd', '/library/d.jpg', 1, {NOW}, 'd', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('turned-off', 'd', '/library/e.jpg', 1, {NOW}, 'e', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at) VALUES
                      ('{OWNER_ID}', 'one', '101', '/library/a.jpg', 'https://a.test/1', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '102', '/library/a.jpg', 'https://a.test/2', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'one', '201', '/library/b.jpg', 'https://a.test/3', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '103', '/library/b.jpg', 'https://a.test/4', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'one', '104', '/library/c.jpg', 'https://a.test/5', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '301', '/library/c.jpg', 'https://a.test/6', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'one', '202', '/library/d.jpg', 'https://a.test/7', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '302', '/library/d.jpg', 'https://a.test/8', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'off', '105', '/library/e.jpg', 'https://a.test/9', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let site = |id: &str, enabled: bool| crate::boorus::Site {
            id: id.into(),
            name: id.into(),
            engine: "e621".into(),
            base: base.clone(),
            username: None,
            key: None,
            cookie: None,
            enabled,
            public: Value::Null,
        };
        let sites = vec![site("one", true), site("two", true), site("off", false)];
        let transport = crate::booru_http::Transport {
            allow_loopback: true,
        };
        let ask = |id: &'static str| {
            let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
            async move {
                let response = file_comments(&database, id.into(), &sites, &transport).await?;
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                Ok::<Value, Error>(serde_json::from_slice(&bytes).unwrap())
            }
        };
        let names = |body: &Value| -> Vec<String> {
            body["sources"]
                .as_array()
                .unwrap()
                .iter()
                .map(|source| source["siteName"].as_str().unwrap().to_owned())
                .collect()
        };

        let both = ask("both").await.unwrap();
        assert_eq!(names(&both), ["one", "two"]);
        assert_eq!(both["sources"][1]["comments"][0]["author"], "fan of 102");
        assert!(both["sources"][1]["sourceUrl"]
            .as_str()
            .unwrap()
            .ends_with("/posts/102"));
        assert_eq!(names(&ask("first-empty").await.unwrap()), ["two"]);
        assert_eq!(names(&ask("one-down").await.unwrap()), ["one"]);
        assert!(ask("empty-and-down").await.is_err());
        assert_eq!(ask("turned-off").await.unwrap()["supported"], false);
        assert!(!asked.lock().unwrap().iter().any(|post| post == "105"));
        server.abort();
    }

    #[tokio::test]
    async fn a_file_saved_from_a_post_reports_the_site_info_stored_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let database =
            Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, site_info, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101',
                              '{{\"engine\":\"e621\",\"score\":22,\"rating\":\"e\"}}', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
        let ask = |id: &'static str| {
            let database = database.clone();
            async move {
                let response = site_info(State(database), Path(id.into())).await.unwrap();
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            }
        };
        assert_eq!(ask("f").await["info"]["score"], 22);
        assert_eq!(ask("f").await["info"]["rating"], "e");
        assert_eq!(ask("lonely").await["info"], Value::Null);
    }
}
