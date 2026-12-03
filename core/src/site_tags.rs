//! Re-reads the posts a booru site tagged, so tags stored before the engine
//! could see categories get them. Reads before it writes and removes nothing
//! up front: a site that starts challenging its callers costs a run and leaves
//! the library alone.

use crate::{
    booru_favorites as remote,
    booru_http::Transport,
    boorus::{self, Site},
    db::{Database, OWNER_ID},
    files::not_found,
    library, source_store, Error, Result,
};
use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

/// Between posts. A booru starts challenging a faster caller than this.
const REQUEST_INTERVAL: Duration = Duration::from_millis(1_500);
const BATCH: i64 = 100;

pub(crate) struct Job {
    state: Mutex<Value>,
    running: Arc<tokio::sync::Mutex<()>>,
    cancelled: AtomicBool,
    /// Sites with favorites saved without their tag categories, re-read after the next
    /// favorites sync.
    pub(crate) waiting: Mutex<HashSet<String>>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            state: Mutex::new(
                json!({"status":"idle","siteId":null,"processed":0,"total":0,"updated":0,"unchanged":0,"failed":0,"startedAt":null,"updatedAt":now(),"error":null}),
            ),
            running: Arc::default(),
            cancelled: AtomicBool::new(false),
            waiting: Mutex::default(),
        }
    }
}

fn now() -> String {
    library::iso_millis(std::time::SystemTime::now())
}

impl Job {
    fn state(&self) -> Result<Value> {
        Ok(self
            .state
            .lock()
            .map_err(|_| Error::Storage("Tag refresh state lock poisoned.".into()))?
            .clone())
    }
    fn update(&self, operation: impl FnOnce(&mut Value)) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| Error::Storage("Tag refresh state lock poisoned.".into()))?;
        operation(&mut state);
        state["updatedAt"] = json!(now());
        Ok(())
    }
    fn count(&self, field: &str) -> Result<()> {
        self.update(|s| {
            s["processed"] = json!(s["processed"].as_u64().unwrap_or(0) + 1);
            s[field] = json!(s[field].as_u64().unwrap_or(0) + 1);
        })
    }
}

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/booru-sites/{id}/tags/refresh", post(start))
        .route("/booru-sites/tags/refresh", get(progress))
        .route("/booru-sites/tags/refresh/cancel", post(cancel))
}

async fn progress(State(db): State<Database>) -> Result<Json<Value>> {
    Ok(Json(db.site_tags.state()?))
}

async fn cancel(State(db): State<Database>) -> Json<Value> {
    let running = db.site_tags.running.try_lock().is_err();
    if running {
        db.site_tags.cancelled.store(true, Ordering::SeqCst);
    }
    Json(json!({"cancelled":running}))
}

/// Files tagged from a source with a post address whose tags were never written from a full
/// answer of that source (`site_tag_reads`). A categorised tag does not tell: the tag vocabulary
/// categorises tags a site sent as general, and Rule34 shows its own categories only on the page.
const STALE: &str = "FROM file_tags t
    JOIN files f ON f.id=t.file_id JOIN library_folders fo ON fo.id=f.folder_id
    WHERE t.source=?1 AND fo.user_id=?2 AND t.source_url IS NOT NULL
      AND NOT EXISTS(SELECT 1 FROM site_tag_reads r WHERE r.file_id=t.file_id AND r.source=t.source)";
const BY_FILE: &str = "GROUP BY t.file_id";

/// Up to `limit` targets after `after`, in file order.
fn targets(
    c: &rusqlite::Connection,
    source: &str,
    after: &str,
    limit: i64,
) -> Result<Vec<(String, String)>> {
    let mut statement = c.prepare(&format!(
        "SELECT t.file_id,MAX(t.source_url) {STALE} AND t.file_id>?3 {BY_FILE} ORDER BY t.file_id LIMIT ?4"
    ))?;
    let rows = statement
        .query_map(params![source, OWNER_ID, after, limit], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

async fn start(State(db): State<Database>, Path(id): Path<String>) -> Result<Response> {
    let Ok(guard) = db.site_tags.running.clone().try_lock_owned() else {
        return Ok(Json(json!({"status":"busy","progress":db.site_tags.state()?})).into_response());
    };
    let Some(site) = boorus::site(&db, id.clone()).await? else {
        return Ok(not_found("Site"));
    };
    // A disabled site receives no requests.
    if !site.enabled {
        return Err(Error::Invalid(
            "Turn this site on in Accounts to re-read its tags.".into(),
        ));
    }
    begin(&db, site, guard, Transport::default()).await?;
    Ok(Json(json!({"status":"started","progress":db.site_tags.state()?})).into_response())
}

/// Remembers that a favorite of `site` was saved without its tag categories.
pub(crate) fn mark(db: &Database, site: &str) {
    match db.site_tags.waiting.lock() {
        Ok(mut waiting) => {
            waiting.insert(site.to_owned());
        }
        Err(_) => eprintln!(
            "[developer] Tag refresh list lock poisoned; {site} keeps its uncategorised tags."
        ),
    }
}

/// Starts the tag refresh of a site marked by `mark`, after a favorites sync. A refresh already
/// running leaves the marks for the next sync; the job takes one site at a time, so the others
/// wait too.
pub(crate) async fn refresh_waiting(db: &Database, transport: Transport) -> Result<()> {
    let next = db
        .site_tags
        .waiting
        .lock()
        .map_err(|_| Error::Storage("Tag refresh list lock poisoned.".into()))?
        .iter()
        .next()
        .cloned();
    let Some(id) = next else {
        return Ok(());
    };
    let Ok(guard) = db.site_tags.running.clone().try_lock_owned() else {
        return Ok(());
    };
    db.site_tags
        .waiting
        .lock()
        .map_err(|_| Error::Storage("Tag refresh list lock poisoned.".into()))?
        .remove(&id);
    match boorus::site(db, id).await? {
        Some(site) if site.enabled => begin(db, site, guard, transport).await,
        // Removed or turned off since: its posts get no requests.
        _ => Ok(()),
    }
}

async fn begin(
    db: &Database,
    site: Site,
    guard: tokio::sync::OwnedMutexGuard<()>,
    transport: Transport,
) -> Result<()> {
    let id = site.id.clone();
    let key = remote::provider(&site);
    let total = db
        .call(move |c| {
            Ok(c.query_row(
                &format!("SELECT count(*) FROM (SELECT 1 {STALE} {BY_FILE})"),
                params![key, OWNER_ID],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await?;
    db.site_tags.cancelled.store(false, Ordering::SeqCst);
    db.site_tags.update(|s| {
        *s = json!({"status":"running","siteId":id,"processed":0,"total":total,"updated":0,"unchanged":0,"failed":0,"startedAt":now(),"updatedAt":now(),"error":null});
    })?;
    let worker = db.clone();
    tokio::spawn(async move {
        let _guard = guard;
        let result = run(&worker, &transport, &site, REQUEST_INTERVAL).await;
        let reported = worker.site_tags.update(|s| match result {
            Ok(()) => s["status"] = json!("done"),
            Err(error) => {
                s["status"] = json!("error");
                s["error"] = json!(error.to_string());
            }
        });
        if let Err(error) = reported {
            eprintln!("Cannot report tag refresh: {error}");
        }
    });
    Ok(())
}

async fn run(db: &Database, t: &Transport, site: &Site, interval: Duration) -> Result<()> {
    let key = remote::provider(site);
    let mut after = String::new();
    let mut first = true;
    loop {
        let (source, cursor) = (key.clone(), after.clone());
        let batch = db
            .call(move |c| targets(c, &source, &cursor, BATCH))
            .await?;
        let Some((last, _)) = batch.last() else {
            return Ok(());
        };
        after = last.clone();
        for (file, url) in batch {
            if !first {
                tokio::time::sleep(interval).await;
            }
            first = false;
            if db.site_tags.cancelled.load(Ordering::SeqCst) {
                return Ok(());
            }
            match refresh(db, t, site, file.clone(), &url).await {
                Ok(true) => db.site_tags.count("updated")?,
                Ok(false) => db.site_tags.count("unchanged")?,
                // One unreachable post is no reason to abandon the rest.
                Err(error) => {
                    eprintln!("Tag refresh failed for file {file}: {error}");
                    db.site_tags.count("failed")?;
                }
            }
        }
    }
}

async fn refresh(
    db: &Database,
    t: &Transport,
    site: &Site,
    file: String,
    url: &str,
) -> Result<bool> {
    let Some(post) = source_store::candidate(site, url) else {
        return Ok(false);
    };
    let Some(snapshot) = db.call(move |c| source_store::file(c, &file)).await? else {
        return Ok(false);
    };
    let Some(tagged) = crate::explore::tagged_post(t, site, &post).await? else {
        return Ok(false);
    };
    let _guard = db.sources.writes.lock().await;
    let (site, url) = (site.clone(), url.to_owned());
    // apply_tags keeps categorised tags when the answer has none.
    db.call(move |c| source_store::apply_tags(c, &snapshot, &site, &url, &tagged))
        .await
}

#[cfg(test)]
mod tests;
