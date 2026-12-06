//! The duplicate policy: a preview plans, for every duplicate group, which file stays, which
//! favorites point at it and which copies are deleted. Confirming saves the policy and leaves a
//! request; only [`watch`] executes requests, so two runs never work on the library at once.
//! Library, favorite and source changes request a fresh run while the policy is enabled.

use crate::{
    booru_engines, booru_favorites as remote,
    booru_http::Transport,
    boorus::{self, Site},
    db::{read_setting, write_setting, Database, OWNER_ID},
    duplicates,
    library::{self, iso_millis},
    Error, Result,
};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

mod apply;
pub(crate) use apply::keep_oldest_place;
mod plan;
use {apply::*, plan::*};

pub(crate) const SETTINGS_KEY: &str = "duplicates.policy";
/// How long a preview stays confirmable; the library may drift after that.
const PREVIEW_TTL_SECONDS: i64 = 15 * 60;
/// How often the worker looks for requests. Also the debounce of a burst.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(crate) const CONFIRMATION_REASON: &str = "settings-confirmation";
const RUN_COLUMNS: &[&str] = &[
    "status",
    "total_groups",
    "processed_groups",
    "added",
    "removed",
    "reused",
    "deleted",
    "needs_attention",
    "error",
    "completed_at",
];

fn now() -> String {
    iso_millis(SystemTime::now())
}

fn conflict(message: &str) -> Response {
    (StatusCode::CONFLICT, Json(json!({"error": message}))).into_response()
}

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/duplicates/settings", get(get_settings).put(put_settings))
        .route("/duplicates/policy/preview", post(preview))
        .route("/duplicates/policy/confirm", post(confirm))
        .route("/duplicates/policy/status", get(status))
        .route("/duplicates/policy/retry", post(retry))
        .route(
            "/duplicates/thumbnails",
            get(get_thumbnails).put(put_thumbnails),
        )
        .route(
            "/duplicates/favorites/recheck",
            get(crate::favorite_links::status),
        )
}

#[derive(Clone)]
struct Policy {
    style: String,
    preferred: Vec<String>,
}

impl Policy {
    fn keeps(&self, provider: &str) -> bool {
        self.style == "favorite_all" || self.preferred.iter().any(|p| p == provider)
    }
}

fn saved_settings(c: &Connection) -> Result<Value> {
    read_setting(
        c,
        SETTINGS_KEY,
        &json!({"enabled": false, "style": null, "preferredProviders": []}),
    )
}

/// The saved settings, with preferred providers limited to the sites configured now.
async fn settings(db: &Database) -> Result<Value> {
    let available: HashSet<String> = boorus::sites(db)
        .await?
        .iter()
        .map(remote::provider)
        .collect();
    let mut saved = db.call(|c| saved_settings(c)).await?;
    let invalid = || Error::Storage("Invalid duplicate preferred providers setting".into());
    let mut seen = HashSet::new();
    let preferred: Vec<Value> = saved["preferredProviders"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|p| p.as_str().ok_or_else(invalid))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|p| available.contains(*p) && seen.insert(*p))
        .map(|p| json!(p))
        .collect();
    saved["preferredProviders"] = json!(preferred);
    if !matches!(
        saved["style"].as_str(),
        Some("favorite_all" | "preferred_only")
    ) {
        saved["style"] = Value::Null;
    }
    Ok(saved)
}

/// Whether the enabled policy keeps every favorite, which is when Explore marks posts already
/// in the gallery.
pub(crate) async fn keeps_every_favorite(db: &Database) -> Result<bool> {
    let saved = db.call(|c| saved_settings(c)).await?;
    Ok(saved["enabled"] == true && saved["style"] == "favorite_all")
}

async fn get_settings(State(db): State<Database>) -> Result<Json<Value>> {
    Ok(Json(settings(&db).await?))
}

async fn put_settings(State(db): State<Database>, body: axum::body::Bytes) -> Result<Json<Value>> {
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if body != json!({"enabled": false}) {
        return Err(Error::Invalid(
            "Settings can only be disabled directly; preview and confirm other changes".into(),
        ));
    }
    let mut current = settings(&db).await?;
    current["enabled"] = json!(false);
    let saved = current.clone();
    db.call(move |c| write_setting(c, SETTINGS_KEY, &saved))
        .await?;
    Ok(Json(current))
}

async fn get_thumbnails(State(db): State<Database>) -> Result<Json<Value>> {
    let enabled = db.call(|c| duplicates::uses_thumbnails(c)).await?;
    Ok(Json(json!({ "enabled": enabled })))
}

/// Lets scans read the thumbnail of a picture whose original is not on this device. The next
/// scan sees a new library stamp, so the library stacks again.
async fn put_thumbnails(
    State(db): State<Database>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let enabled = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|body| body["enabled"].as_bool())
        .ok_or_else(|| {
            Error::Invalid("Send {\"enabled\": true} or {\"enabled\": false}.".into())
        })?;
    db.call(move |c| {
        write_setting(
            c,
            duplicates::THUMBNAILS_KEY,
            &json!({ "enabled": enabled }),
        )?;
        request(c, "thumbnails-setting")
    })
    .await?;
    Ok(Json(json!({ "enabled": enabled })))
}

/// Asks the worker for a run of the enabled policy; requests waiting for the worker merge.
/// A disabled policy takes no request: the worker would drop it.
pub(crate) fn request(c: &Connection, reason: &str) -> Result<()> {
    if saved_settings(c)?["enabled"] == true {
        request_run(c, reason, None)?;
    }
    Ok(())
}

/// Requests a run after a library, favorite or source change. The change already happened, so
/// a failed request is logged rather than reported; the next change or a retry requests again.
pub(crate) async fn notify(db: &Database, reason: &'static str) {
    if let Err(error) = db.call(move |c| request(c, reason)).await {
        eprintln!("Cannot request a duplicate policy run ({reason}): {error}");
    }
}

fn unix_millis(text: &str) -> Option<i64> {
    let parsed =
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()?;
    i64::try_from(parsed.unix_timestamp_nanos() / 1_000_000).ok()
}

fn request_run(c: &Connection, reason: &str, preview: Option<&str>) -> Result<()> {
    let existing: Option<(String, Option<String>, String)> = c
        .query_row(
            "SELECT reasons, preview_id, requested_at FROM duplicate_policy_requests WHERE user_id = ?1",
            [OWNER_ID],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let mut reasons: Vec<String> = match &existing {
        Some((raw, _, _)) => serde_json::from_str(raw)
            .map_err(|e| Error::Storage(format!("Invalid duplicate policy request: {e}")))?,
        None => Vec::new(),
    };
    reasons.push(reason.to_owned());
    reasons.sort();
    reasons.dedup();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::Storage(e.to_string()))?
        .as_millis() as i64;
    // The worker deletes a request by this value, so a renewal in the same millisecond still changes it.
    let at = existing
        .as_ref()
        .and_then(|(_, _, at)| unix_millis(at))
        .map_or(now_ms, |previous| now_ms.max(previous + 1));
    let requested_at = iso_millis(UNIX_EPOCH + Duration::from_millis(at as u64));
    let preview = preview
        .map(str::to_owned)
        .or_else(|| existing.and_then(|(_, p, _)| p));
    c.execute(
        "INSERT OR REPLACE INTO duplicate_policy_requests (user_id, reasons, preview_id, requested_at) VALUES (?1, ?2, ?3, ?4)",
        params![OWNER_ID, serde_json::to_string(&reasons).map_err(|e| Error::Storage(e.to_string()))?, preview, requested_at],
    )?;
    Ok(())
}

fn create_run(c: &Connection, kind: &str, policy: &Policy, reason: &str) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let at = now();
    c.execute(
        "INSERT INTO duplicate_policy_runs (id, user_id, kind, status, style, preferred_providers, reason, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![id, OWNER_ID, kind, if kind == "apply" { "running" } else { "planning" }, policy.style,
            json!(policy.preferred).to_string(), reason, at],
    )?;
    Ok(id)
}

fn update_run(c: &Connection, id: &str, patch: Value) -> Result<()> {
    let mut sets = vec!["updated_at = ?1".to_owned()];
    let mut values: Vec<rusqlite::types::Value> = vec![now().into()];
    for (key, value) in patch.as_object().into_iter().flatten() {
        if !RUN_COLUMNS.contains(&key.as_str()) {
            return Err(Error::Storage(format!(
                "unknown duplicate run column {key}"
            )));
        }
        let unsupported = || {
            Error::Storage(format!(
                "unsupported value for duplicate run column {key}: {value}"
            ))
        };
        values.push(match value {
            Value::Null => rusqlite::types::Value::Null,
            Value::String(text) => text.clone().into(),
            Value::Number(n) => n.as_i64().ok_or_else(unsupported)?.into(),
            _ => return Err(unsupported()),
        });
        sets.push(format!("{key} = ?{}", values.len()));
    }
    values.push(id.to_owned().into());
    c.execute(
        &format!(
            "UPDATE duplicate_policy_runs SET {} WHERE id = ?{}",
            sets.join(", "),
            values.len()
        ),
        rusqlite::params_from_iter(values),
    )?;
    Ok(())
}

struct Planned {
    group: String,
    kind: &'static str,
    provider: Option<String>,
    remote_id: Option<String>,
    file_id: Option<String>,
    file_name: Option<String>,
    message: String,
}

/// Inserts the planned actions in order; the caller holds the transaction.
fn add_actions(c: &Connection, run: &str, actions: &[Planned]) -> Result<()> {
    let at = now();
    for (position, a) in actions.iter().enumerate() {
        c.execute(
            "INSERT INTO duplicate_policy_actions (id, run_id, group_key, kind, status, provider, remote_id, file_id, file_name, message, position, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'planned', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![uuid::Uuid::new_v4().to_string(), run, a.group, a.kind, a.provider, a.remote_id, a.file_id, a.file_name, a.message, position as i64, at],
        )?;
    }
    Ok(())
}

fn run_json(c: &Connection, filter: &str, value: &str) -> Result<Option<Value>> {
    let run = c
        .query_row(
            &format!("SELECT * FROM duplicate_policy_runs WHERE user_id = ?1 AND {filter} ORDER BY created_at DESC, rowid DESC LIMIT 1"),
            params![OWNER_ID, value],
            |r| {
                let preferred: String = r.get("preferred_providers")?;
                Ok(json!({
                    "id": r.get::<_, String>("id")?, "kind": r.get::<_, String>("kind")?, "status": r.get::<_, String>("status")?,
                    "style": r.get::<_, String>("style")?,
                    "preferredProviders": serde_json::from_str::<Vec<String>>(&preferred)
                        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
                    "reason": r.get::<_, String>("reason")?, "totalGroups": r.get::<_, i64>("total_groups")?,
                    "processedGroups": r.get::<_, i64>("processed_groups")?,
                    "counts": {"added": r.get::<_, i64>("added")?, "removed": r.get::<_, i64>("removed")?, "reused": r.get::<_, i64>("reused")?,
                        "deleted": r.get::<_, i64>("deleted")?, "needsAttention": r.get::<_, i64>("needs_attention")?},
                    "error": r.get::<_, Option<String>>("error")?, "createdAt": r.get::<_, String>("created_at")?,
                    "updatedAt": r.get::<_, String>("updated_at")?, "completedAt": r.get::<_, Option<String>>("completed_at")?,
                }))
            },
        )
        .optional()?;
    let Some(mut run) = run else { return Ok(None) };
    let mut statement = c.prepare(
        "SELECT id, group_key, kind, status, provider, remote_id, file_id, file_name, message, position
         FROM duplicate_policy_actions WHERE run_id = ?1 ORDER BY group_key, position",
    )?;
    let actions = statement
        .query_map([run["id"].as_str().unwrap_or_default()], |r| {
            Ok(json!({"id": r.get::<_, String>(0)?, "groupKey": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                "status": r.get::<_, String>(3)?, "provider": r.get::<_, Option<String>>(4)?, "remoteId": r.get::<_, Option<String>>(5)?,
                "fileId": r.get::<_, Option<String>>(6)?, "fileName": r.get::<_, Option<String>>(7)?, "message": r.get::<_, String>(8)?,
                "position": r.get::<_, i64>(9)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    run["actions"] = json!(actions);
    Ok(Some(run))
}

async fn preview(State(db): State<Database>, body: axum::body::Bytes) -> Result<Json<Value>> {
    let body: Value =
        serde_json::from_slice(&body).map_err(|_| Error::Invalid("Invalid payload".into()))?;
    let style = body["style"]
        .as_str()
        .filter(|s| matches!(*s, "favorite_all" | "preferred_only"))
        .ok_or_else(|| Error::Invalid("Invalid payload".into()))?;
    let preferred: Vec<String> = match body.get("preferredProviders") {
        None => Vec::new(),
        Some(list) => list
            .as_array()
            .ok_or_else(|| Error::Invalid("Invalid payload".into()))?
            .iter()
            .map(|p| {
                p.as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| Error::Invalid("Invalid payload".into()))
            })
            .collect::<Result<_>>()?,
    };
    if style == "preferred_only" && preferred.is_empty() {
        return Err(Error::Invalid(
            "Select at least one preferred provider".into(),
        ));
    }
    let available: HashSet<String> = boorus::sites(&db)
        .await?
        .iter()
        .map(remote::provider)
        .collect();
    if preferred.iter().collect::<HashSet<_>>().len() != preferred.len()
        || preferred.iter().any(|p| !available.contains(p))
    {
        return Err(Error::Invalid(
            "Preferred providers must be configured sites".into(),
        ));
    }
    Ok(Json(
        create_preview(
            &db,
            Policy {
                style: style.into(),
                preferred,
            },
            "settings-preview",
        )
        .await?,
    ))
}

enum Refusal {
    /// The preview is gone, applied or expired.
    Conflict,
    Busy,
}

/// A preview still confirmable, with its policy, or why it is not.
fn confirmable(
    c: &Connection,
    id: &str,
) -> Result<std::result::Result<(Value, Policy), &'static str>> {
    let Some(run) = run_json(c, "id = ?2", id)? else {
        return Ok(Err("Preview is no longer available"));
    };
    if run["kind"] != "preview" || run["status"] != "ready" {
        return Ok(Err("Preview is no longer available"));
    }
    let expired: bool = c.query_row(
        "SELECT (julianday('now') - julianday(created_at)) * 86400 > ?2 FROM duplicate_policy_runs WHERE id = ?1",
        params![id, PREVIEW_TTL_SECONDS], |r| r.get(0))?;
    if expired {
        return Ok(Err("Preview expired; create a new preview"));
    }
    let policy = Policy {
        style: run["style"].as_str().unwrap_or_default().to_owned(),
        preferred: serde_json::from_value(run["preferredProviders"].clone())
            .map_err(|e| Error::Storage(e.to_string()))?,
    };
    Ok(Ok((run, policy)))
}

async fn confirm(State(db): State<Database>, body: axum::body::Bytes) -> Result<Response> {
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = body["previewId"]
        .as_str()
        .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        .ok_or_else(|| Error::Invalid("Invalid payload".into()))?
        .to_owned();
    db.call(move |c| {
        let transaction = c.transaction()?;
        let policy = match confirmable(&transaction, &id)? {
            Ok((_, policy)) => policy,
            Err(message) => return Ok(conflict(message)),
        };
        write_setting(&transaction, SETTINGS_KEY, &json!({"enabled": true, "style": policy.style, "preferredProviders": policy.preferred}))?;
        request_run(&transaction, CONFIRMATION_REASON, Some(&id))?;
        transaction.commit()?;
        Ok(Json(json!({"status": "queued"})).into_response())
    })
    .await
}

async fn status(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| {
        let queued: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM duplicate_policy_requests WHERE user_id = ?1)",
            [OWNER_ID],
            |r| r.get(0),
        )?;
        Ok(Json(
            json!({"latestRun": run_json(c, "kind = ?2", "apply")?, "queued": queued}),
        ))
    })
    .await
}

async fn retry(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| request(c, "manual-retry")).await?;
    Ok(Json(json!({"status": "queued"})))
}

struct Request {
    reasons: Vec<String>,
    preview: Option<String>,
    requested_at: String,
}

async fn run_request(db: &Database, request: &Request) -> Result<std::result::Result<(), Refusal>> {
    // Confirming enables the policy; turning it off before the worker gets here cancels the run.
    if db.call(|c| saved_settings(c)).await?["enabled"] != true {
        return Ok(Ok(()));
    }
    let mut reasons = request.reasons.clone();
    if let Some(preview) = &request.preview {
        match apply(db, preview.clone(), reasons.join(",")).await? {
            Ok(()) => {
                // Triggers merged into the confirmation came after its plan, so they need a fresh one.
                reasons.retain(|r| r != CONFIRMATION_REASON);
                if reasons.is_empty() {
                    return Ok(Ok(()));
                }
            }
            Err(Refusal::Busy) => return Ok(Err(Refusal::Busy)),
            // The confirmed preview expired while waiting; the saved policy plans the same result below.
            Err(Refusal::Conflict) => {}
        }
    }
    let saved = db.call(|c| saved_settings(c)).await?;
    let Some(style) = saved["style"].as_str().filter(|_| saved["enabled"] == true) else {
        return Ok(Ok(()));
    };
    let policy = Policy {
        style: style.to_owned(),
        preferred: settings(db).await?["preferredProviders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_owned))
            .collect(),
    };
    let preview = create_preview(db, policy, "settings-preview").await?;
    if preview["status"] != "ready" {
        return Ok(Ok(()));
    }
    apply(
        db,
        preview["id"].as_str().unwrap_or_default().to_owned(),
        format!("automatic:{}", reasons.join(",")),
    )
    .await
}

/// Executes waiting requests. A request renewed while its run was in progress keeps its row and
/// is served on the next pass; so does one that finds another run in progress.
pub(crate) async fn process(db: &Database) -> Result<()> {
    let request = db.call(|c| {
        if active_apply(c)? {
            return Ok(None);
        }
        Ok(c.query_row("SELECT reasons, preview_id, requested_at FROM duplicate_policy_requests WHERE user_id = ?1", [OWNER_ID], |r| {
            Ok(Request {
                reasons: serde_json::from_str(&r.get::<_, String>(0)?)
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
                preview: r.get(1)?,
                requested_at: r.get(2)?,
            })
        }).optional()?)
    }).await?;
    let Some(request) = request else {
        return Ok(());
    };
    match run_request(db, &request).await {
        Ok(Err(Refusal::Busy)) => return Ok(()),
        Ok(_) => {}
        Err(error) => eprintln!(
            "Duplicate policy run failed ({}): {error}",
            request.reasons.join(",")
        ),
    }
    let at = request.requested_at;
    db.call(move |c| {
        c.execute(
            "DELETE FROM duplicate_policy_requests WHERE user_id = ?1 AND requested_at = ?2",
            params![OWNER_ID, at],
        )?;
        Ok(())
    })
    .await
}

/// Resumes runs a restart interrupted, then serves requests until the task is dropped.
pub(crate) async fn watch(db: Database) {
    let recovered = db.call(|c| {
        let interrupted = active_apply(c)?;
        if interrupted {
            c.execute(&format!("UPDATE duplicate_policy_runs SET status = 'failed', error = 'Run interrupted by restart', updated_at = {now}, completed_at = {now}
                WHERE kind = 'apply' AND status = 'running'", now = library::NOW), [])?;
            request_run(c, "resume-after-restart", None)?;
        }
        Ok(())
    }).await;
    if let Err(error) = recovered {
        eprintln!("Cannot recover duplicate policy runs: {error}");
    }
    loop {
        if let Err(error) = process(&db).await {
            eprintln!("Duplicate policy: {error}");
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests;
