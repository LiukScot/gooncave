//! History: the posts behind the read marks and the files opened in the Gallery, newest first.

use crate::{
    boorus,
    db::{Database, OWNER_ID},
    explore, Error, Result,
};
use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

const PAGE_SIZE: usize = 40;
const MAX_PAGE_SIZE: usize = 100;
// Room for the tags, which History searches.
const MAX_SNAPSHOT_BYTES: usize = 16384;
const MAX_TAGS: usize = 512;
const MAX_SEARCH_TAGS: usize = 16;
const MAX_REMOVED: usize = 500;
const MAX_URL_LENGTH: usize = 2048;
const MAX_TEXT_LENGTH: usize = 256;
const MAX_POOLS: usize = 64;
/// `siteId` of a History entry that is a Gallery file; the file's id is its `remoteId`.
const LIBRARY_SITE: &str = "library";

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/read-marks/history", get(history))
        .route("/read-marks/history/remove", post(remove))
}

/// The fields of a post that hold on any device, from an untrusted copy of one Explore showed.
/// Media this core proxies are kept as the site's own address, which `explore::decorate` signs
/// again when the post is shown. `None` when the copy is not a post of `site_id`/`remote_id`.
pub(crate) fn snapshot(key: &[u8], site_id: &str, remote_id: &str, post: &Value) -> Option<String> {
    let post = post.as_object()?;
    if post.get("remoteId")?.as_str()? != remote_id {
        return None;
    }
    let mut kept = Map::new();
    kept.insert("remoteId".into(), json!(remote_id));
    for field in ["previewUrl", "sampleUrl", "fileUrl"] {
        let url = match post.get(field) {
            None | Some(Value::Null) => Value::Null,
            Some(Value::String(url)) if url.len() <= MAX_URL_LENGTH => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    json!(url)
                } else {
                    let (site, raw) = explore::verified_media(key, url)?;
                    if site != site_id {
                        return None;
                    }
                    json!(raw)
                }
            }
            _ => return None,
        };
        kept.insert(field.into(), url);
    }
    for field in ["width", "height", "score", "favCount", "fileSize"] {
        let number = match post.get(field) {
            None | Some(Value::Null) => Value::Null,
            Some(Value::Number(number)) => Value::Number(number.clone()),
            _ => return None,
        };
        kept.insert(field.into(), number);
    }
    for field in [
        "rating",
        "md5",
        "createdAt",
        "uploader",
        "fileExt",
        "parentId",
    ] {
        let text = match post.get(field) {
            None | Some(Value::Null) => Value::Null,
            Some(Value::String(text)) if text.len() <= MAX_TEXT_LENGTH => json!(text),
            _ => return None,
        };
        kept.insert(field.into(), text);
    }
    let has_children = match post.get("hasChildren") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        _ => return None,
    };
    kept.insert("hasChildren".into(), json!(has_children));
    let pools = match post.get("poolIds") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Array(ids))
            if ids.len() <= MAX_POOLS
                && ids
                    .iter()
                    .all(|id| id.as_str().is_some_and(|id| id.len() <= MAX_TEXT_LENGTH)) =>
        {
            Value::Array(ids.clone())
        }
        _ => return None,
    };
    kept.insert("poolIds".into(), pools);
    // A post from Explore has `tags`; a snapshot synced from another device has `tagNames`.
    let names: Vec<&str> = match (post.get("tagNames"), post.get("tags")) {
        (Some(Value::Array(names)), _) => names.iter().map(Value::as_str).collect::<Option<_>>()?,
        (_, Some(Value::Array(tags))) => tags
            .iter()
            .map(|tag| tag.get("tag").and_then(Value::as_str))
            .collect::<Option<_>>()?,
        (None | Some(Value::Null), None | Some(Value::Null)) => Vec::new(),
        _ => return None,
    };
    // Tags only serve the search: ones that do not fit are left out, never the post.
    let names: Vec<&str> = names
        .into_iter()
        .filter(|name| name.len() <= MAX_TEXT_LENGTH)
        .take(MAX_TAGS)
        .collect();
    let without_tags = Value::Object(kept.clone()).to_string();
    kept.insert("tagNames".into(), json!(names));
    let text = Value::Object(kept).to_string();
    if text.len() <= MAX_SNAPSHOT_BYTES {
        Some(text)
    } else {
        (without_tags.len() <= MAX_SNAPSHOT_BYTES).then_some(without_tags)
    }
}

fn page_size(query: &HashMap<String, String>) -> Result<usize> {
    match query.get("limit") {
        None => Ok(PAGE_SIZE),
        Some(raw) => raw
            .parse()
            .ok()
            .filter(|limit| (1..=MAX_PAGE_SIZE).contains(limit))
            .ok_or_else(|| Error::Invalid(format!("limit must be 1 through {MAX_PAGE_SIZE}."))),
    }
}

/// The tags every entry must have, from `tags` separated by spaces or commas.
fn search_tags(query: &HashMap<String, String>) -> Result<Vec<String>> {
    let mut tags: Vec<String> = query
        .get("tags")
        .map(|raw| {
            raw.split([' ', ','])
                .filter(|tag| !tag.is_empty())
                .map(str::to_lowercase)
                .collect()
        })
        .unwrap_or_default();
    tags.sort();
    tags.dedup();
    if tags.len() > MAX_SEARCH_TAGS || tags.iter().any(|tag| tag.len() > MAX_TEXT_LENGTH) {
        return Err(Error::Invalid(format!(
            "Search at most {MAX_SEARCH_TAGS} tags of at most {MAX_TEXT_LENGTH} characters."
        )));
    }
    Ok(tags)
}

/// `since` as the timestamp format of `read_at`, so the two compare as text.
fn since(query: &HashMap<String, String>) -> Result<Option<String>> {
    query
        .get("since")
        .map(|raw| {
            chrono::DateTime::parse_from_rfc3339(raw)
                .map(|at| {
                    at.with_timezone(&chrono::Utc)
                        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                        .to_string()
                })
                .map_err(|_| Error::Invalid("since must be an RFC 3339 time.".into()))
        })
        .transpose()
}

/// `readAt|entryKey` of the last entry of the previous page.
fn cursor(query: &HashMap<String, String>) -> Result<Option<(String, String)>> {
    query
        .get("cursor")
        .map(|raw| {
            raw.split_once('|')
                .filter(|(read_at, key)| !read_at.is_empty() && key.contains(':'))
                .map(|(read_at, key)| (read_at.to_owned(), key.to_owned()))
                .ok_or_else(|| Error::Invalid("Supply the cursor of the previous page.".into()))
        })
        .transpose()
}

async fn history(
    State(db): State<Database>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let limit = page_size(&query)?;
    let after = cursor(&query)?;
    let tags = search_tags(&query)?;
    let since = since(&query)?;
    let wanted: Option<HashSet<String>> = query.get("sites").map(|ids| {
        ids.split(',')
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    });
    // A mark of a deleted site has nothing to show.
    let sites: HashMap<String, boorus::Site> = boorus::sites(&db)
        .await?
        .into_iter()
        .filter(|site| wanted.as_ref().is_none_or(|ids| ids.contains(&site.id)))
        .map(|site| (site.id.clone(), site))
        .collect();
    let site_ids: Vec<String> = sites.keys().cloned().collect();
    let rows: Vec<(String, String, Option<String>)> = db
        .call(move |c| {
            let numbered = |from: usize, count: usize| {
                (from..from + count)
                    .map(|index| format!("?{index}"))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            // Gallery files match the way Gallery search does: through aliases, without tags removed by hand.
            let mut canonical = tags
                .iter()
                .map(|tag| crate::tags::canonical(c, tag))
                .collect::<Result<Vec<_>>>()?;
            canonical.sort();
            canonical.dedup();
            let placeholders = numbered(8, site_ids.len());
            let tag_placeholders = numbered(8 + site_ids.len(), tags.len());
            let canonical_placeholders =
                numbered(8 + site_ids.len() + tags.len(), canonical.len());
            let mut values: Vec<rusqlite::types::Value> = vec![
                OWNER_ID.to_owned().into(),
                after.as_ref().map(|(read_at, _)| read_at.clone()).into(),
                after.as_ref().map(|(_, key)| key.clone()).into(),
                ((limit + 1) as i64).into(),
                since.into(),
                (tags.len() as i64).into(),
                (canonical.len() as i64).into(),
            ];
            values.extend(site_ids.into_iter().map(Into::into));
            values.extend(tags.into_iter().map(Into::into));
            values.extend(canonical.into_iter().map(Into::into));
            let mut statement = c.prepare(&format!(
                // A limit per arm lets the post marks come ordered from their index and stop early;
                // one ORDER BY over both would sort every mark for each page.
                "SELECT entry, read_at, post FROM (
                    SELECT * FROM (
                        SELECT item_key AS entry, read_at, post FROM read_marks
                        WHERE scope = 'post' AND user_id = ?1 AND post IS NOT NULL
                          AND (?2 IS NULL OR (read_at, item_key) < (?2, ?3))
                          AND substr(item_key, 1, instr(item_key, ':') - 1) IN ({placeholders})
                          AND (?5 IS NULL OR read_at >= ?5)
                          AND (?6 = 0 OR (SELECT count(DISTINCT lower(t.value)) FROM json_each(post, '$.tagNames') t
                                          WHERE lower(t.value) IN ({tag_placeholders})) = ?6)
                        ORDER BY read_at DESC, item_key DESC LIMIT ?4)
                    UNION ALL
                    SELECT * FROM (
                        SELECT '{LIBRARY_SITE}:' || m.item_key AS entry, m.read_at, NULL AS post FROM read_marks m
                        JOIN files f ON f.id = m.item_key JOIN library_folders lf ON lf.id = f.folder_id
                        WHERE m.scope = 'opened' AND m.user_id = ?1
                          AND f.sha256 NOT IN (SELECT sha256 FROM trash)
                          AND (?2 IS NULL OR (m.read_at, '{LIBRARY_SITE}:' || m.item_key) < (?2, ?3))
                          AND (?5 IS NULL OR m.read_at >= ?5)
                          AND (?7 = 0 OR (SELECT count(DISTINCT ft.canonical_tag) FROM file_tags ft
                                          WHERE ft.file_id = m.item_key AND ft.canonical_tag IN ({canonical_placeholders})
                                            AND NOT EXISTS (SELECT 1 FROM file_tag_suppressions s
                                                            WHERE s.file_id = ft.file_id AND s.tag = ft.tag)) = ?7)
                        ORDER BY m.read_at DESC, entry DESC LIMIT ?4)
                 ) ORDER BY read_at DESC, entry DESC LIMIT ?4"
            ))?;
            let rows = statement
                .query_map(rusqlite::params_from_iter(values), |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    let more = rows.len() > limit;
    let rows = &rows[..rows.len().min(limit)];
    let next_cursor = more
        .then(|| {
            rows.last()
                .map(|(key, read_at, _)| format!("{read_at}|{key}"))
        })
        .flatten();

    let mut by_site: HashMap<&str, Vec<Value>> = HashMap::new();
    let mut opened: HashMap<String, String> = HashMap::new();
    for (key, read_at, post) in rows {
        let Some((site, id)) = key.split_once(':') else {
            continue;
        };
        let Some(post) = post else {
            opened.insert(id.to_owned(), read_at.clone());
            continue;
        };
        let mut post: Value = serde_json::from_str(post)
            .map_err(|e| Error::Storage(format!("Invalid saved history post {key}: {e}")))?;
        post["readAt"] = json!(read_at);
        post["tags"] = json!([]);
        post["favorited"] = Value::Null;
        post["voted"] = Value::Null;
        by_site.entry(site).or_default().push(post);
    }
    let key = explore::media_key(&db).await?;
    let mut shown: HashMap<String, Value> = HashMap::new();
    for (site, posts) in by_site {
        let Some(site_row) = sites.get(site) else {
            continue;
        };
        for post in explore::decorate(&db, site_row, posts, &key).await? {
            shown.insert(
                format!("{site}:{}", post["remoteId"].as_str().unwrap_or_default()),
                post,
            );
        }
    }
    shown.extend(opened_entries(&db, opened).await?);
    with_library_copies(&db, &mut shown).await?;
    let posts: Vec<Value> = rows
        .iter()
        .filter_map(|(key, _, _)| shown.remove(key))
        .collect();
    Ok(Json(json!({"posts": posts, "nextCursor": next_cursor})))
}

/// Takes entries out of History by dropping their read marks, so the posts count as unread again.
/// `entries` holds History keys: `site:remoteId`, or `library:fileId` for a Gallery file.
async fn remove(
    State(db): State<Database>,
    payload: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let invalid = || {
        Error::Invalid(format!(
            "Send entries: 1 through {MAX_REMOVED} History keys of the form site:id."
        ))
    };
    let Json(body) = payload.map_err(|_| invalid())?;
    let entries: Vec<(String, String)> = body
        .get("entries")
        .and_then(Value::as_array)
        .filter(|entries| (1..=MAX_REMOVED).contains(&entries.len()))
        .and_then(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let (site, id) = entry
                        .as_str()
                        .filter(|entry| entry.len() <= MAX_TEXT_LENGTH)?
                        .split_once(':')?;
                    (!site.is_empty() && !id.is_empty()).then(|| (site.to_owned(), id.to_owned()))
                })
                .collect()
        })
        .ok_or_else(invalid)?;
    db.call(move |c| {
        let tx = c.transaction()?;
        let mut removed = 0;
        for (site, id) in &entries {
            removed += if site == LIBRARY_SITE {
                tx.execute(
                    "DELETE FROM read_marks WHERE scope IN ('opened', 'file') AND item_key = ?1 AND user_id = ?2",
                    rusqlite::params![id, OWNER_ID],
                )?
            } else {
                tx.execute(
                    "DELETE FROM read_marks WHERE scope = 'post' AND item_key = ?1 AND user_id = ?2",
                    rusqlite::params![format!("{site}:{id}"), OWNER_ID],
                )?
            };
        }
        tx.commit()?;
        Ok(Json(json!({"removed": removed})))
    })
    .await
}

/// Gallery files as History entries, in the shape of a post so one grid shows both.
/// `opened` maps a file's id to when it was opened; a file deleted since is left out.
async fn opened_entries(
    db: &Database,
    opened: HashMap<String, String>,
) -> Result<HashMap<String, Value>> {
    db.call(move |c| {
        let placeholders = vec!["?"; opened.len()].join(",");
        let mut statement = c.prepare(&format!(
            "SELECT id, width, height, size_bytes, thumb_path FROM files WHERE id IN ({placeholders})"
        ))?;
        let entries = statement
            .query_map(rusqlite::params_from_iter(opened.keys()), |row| {
                let id: String = row.get(0)?;
                Ok((format!("{LIBRARY_SITE}:{id}"), json!({
                    "remoteId": id, "siteId": LIBRARY_SITE, "siteName": "Gallery", "engine": LIBRARY_SITE,
                    "sourceUrl": "", "previewUrl": crate::files::thumb_url(row.get::<_, Option<String>>(4)?.as_deref()),
                    "sampleUrl": null, "fileUrl": null, "width": row.get::<_, Option<i64>>(1)?,
                    "height": row.get::<_, Option<i64>>(2)?, "fileSize": row.get::<_, i64>(3)?,
                    "score": null, "rating": null, "md5": null, "createdAt": null, "favCount": null,
                    "uploader": null, "fileExt": null, "parentId": null, "hasChildren": false, "poolIds": [],
                    "tags": [], "favorited": false, "voted": null, "read": true, "readAt": opened[&id],
                    "libraryFileId": id,
                })))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        Ok(entries)
    })
    .await
}

/// Says which entries have their original on this device, the only ones that open offline.
async fn with_library_copies(db: &Database, shown: &mut HashMap<String, Value>) -> Result<()> {
    let ids: Vec<String> = shown
        .values()
        .filter_map(|entry| entry["libraryFileId"].as_str().map(str::to_owned))
        .collect();
    let copies: HashMap<String, (String, Option<String>)> = db
        .call(move |c| {
            let placeholders = vec!["?"; ids.len()].join(",");
            let mut statement = c.prepare(&format!(
                "SELECT id, location_type, thumb_path FROM files WHERE id IN ({placeholders})"
            ))?;
            let copies = statement
                .query_map(rusqlite::params_from_iter(&ids), |row| {
                    Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
                })?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?;
            Ok(copies)
        })
        .await?;
    for entry in shown.values_mut() {
        let Some((location, thumb)) = entry["libraryFileId"]
            .as_str()
            .and_then(|id| copies.get(id))
        else {
            continue;
        };
        entry["libraryLocation"] = json!(location);
        entry["libraryThumbUrl"] = json!(crate::files::thumb_url(thumb.as_deref()));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
