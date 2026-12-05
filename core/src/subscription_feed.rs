//! The Subscriptions feed, saved on this device (ADR 0005). A sync reads each search from its
//! newest post down to the newest one it saved before; the feed lists the saved posts by date and
//! reads older pages only when the reader reaches the oldest saved date of a search that may have
//! more.
use crate::{
    booru_http::Transport,
    boorus::{self, Site},
    db::{Database, SyncProgress, OWNER_ID},
    explore, subscription_store as store,
    subscriptions::{self as subs, Position},
    Error, Result,
};
use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

mod reading;
mod saved;
mod syncing;
pub(crate) use reading::*;
use {saved::*, syncing::*};

const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);
/// A search synced this recently is not read again, so opening the feed asks no site for searches
/// the periodic sync or an earlier opening just read. Shorter than [`SYNC_EVERY`], so the periodic
/// sync still reads every search.
const SYNCED_RECENTLY: i64 = 5 * 60;
const RETENTION_DAYS: i64 = 365;
/// Pages a sync reads per search before it stops looking for the newest post saved before; the
/// posts in between are then read as older posts.
const MAX_NEW_PAGES: usize = 25;
/// Newest post IDs kept per search to recognise where the last sync stopped.
const HEAD_IDS: usize = 40;
/// How long one feed page may spend reading older posts from the sites.
const READ_BUDGET: Duration = Duration::from_secs(8);

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/explore/subscriptions", get(feed))
        .route("/explore/subscriptions/new", get(new_posts))
        .route("/explore/subscriptions/progress", get(progress))
}

#[derive(Clone, Debug)]
struct Row {
    /// Index into the sites being read.
    site: usize,
    query: Vec<String>,
    head: Vec<String>,
    tail: Position,
    tail_at: Option<i64>,
    synced_at: i64,
}
impl Row {
    fn unread(&self) -> bool {
        self.tail_at.is_none() && !self.tail.done
    }
    /// Whether opening the feed has to read this search before it answers: never read, or on a
    /// site read through the browser, which the periodic sync leaves out, and not read for a
    /// sync period. Read after the answer, its posts would land among posts already shown.
    fn behind(&self, site: &Site, now: i64) -> bool {
        self.unread()
            || (crate::browser::site(&site.base).is_some()
                && self.synced_at < now - SYNC_EVERY.as_secs() as i64)
    }
}
fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}
fn damaged() -> Error {
    Error::Storage(
        "The saved feed is damaged. Remove and add a subscription to read it again.".into(),
    )
}
fn query_key(query: &[String]) -> String {
    json!(query).to_string()
}

/// Reads the new posts of every enabled site. `background` leaves out sites whose pages only
/// GoonCave's browser can load: each sync would start a browser process, and opening the feed
/// syncs them. A sync already running covers this one.
pub(crate) async fn sync(db: &Database, t: &Transport, background: bool) {
    let Ok(_guard) = db.subscription_feed.try_lock() else {
        return;
    };
    let sites = match boorus::sites(db).await {
        Ok(sites) => sites
            .into_iter()
            .filter(|s| s.enabled && !(background && crate::browser::site(&s.base).is_some()))
            .collect::<Vec<_>>(),
        Err(e) => {
            eprintln!("[developer] The subscriptions sync could not read the sites: {e}");
            return;
        }
    };
    if sites.iter().any(|s| s.engine == "furaffinity") {
        // The inbox follows the watchlist; a running watchlist sync (Settings) covers it.
        if let Ok(_watchlist) = db.subscriptions.try_lock() {
            match subs::sync_artists(db, t, &sites).await {
                Ok(errors) => {
                    for error in errors {
                        eprintln!("[developer] FurAffinity watchlist sync failed: {error}");
                    }
                }
                Err(e) => eprintln!("[developer] FurAffinity watchlist sync failed: {e}"),
            }
        }
    }
    for (site, error) in sync_sites(db, t, &sites, false).await {
        eprintln!(
            "[developer] The subscriptions of {} did not sync: {error}",
            sites[site].name
        );
    }
}
/// Syncs `sites`, or with `opening` only the searches the feed has to read before it answers
/// (see [`Row::behind`]). The caller holds `subscription_feed`. Returns the first error of each
/// site that failed, by index.
async fn sync_sites(
    db: &Database,
    t: &Transport,
    sites: &[Site],
    opening: bool,
) -> HashMap<usize, String> {
    let rows = match prepare(db, t, sites).await {
        Ok(rows) => rows,
        Err(e) => return (0..sites.len()).map(|i| (i, e.to_string())).collect(),
    };
    let cutoff = now() - RETENTION_DAYS * 86_400;
    if let Err(e) = db
        .call(move |c| {
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM subscription_posts WHERE sort_at < ?1",
                [cutoff],
            )?;
            // The feed ends where the kept posts end: reading on would show posts the next sync
            // deletes, and leave a gap where it already did.
            tx.execute(
                "UPDATE subscription_searches SET done=1 WHERE tail_at < ?1",
                [cutoff],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    {
        eprintln!("[developer] Old subscription posts were not deleted: {e}");
    }
    let recent = now() - SYNCED_RECENTLY;
    let rows = rows
        .into_iter()
        .filter(|r| {
            if opening {
                r.behind(&sites[r.site], now())
            } else {
                r.unread() || r.synced_at < recent
            }
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return HashMap::new();
    }
    *db.subscription_progress
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(SyncProgress {
        total: rows.len(),
        sites: site_names(sites, &rows),
        ..SyncProgress::default()
    });
    let reported = Reported(db);
    let (saved, failed) = run(db, t, sites, rows, sync_job, true).await;
    drop(reported);
    hits(db, sites, &saved).await;
    failed
}
/// The names of the sites `rows` read, each once, as the progress shows them.
fn site_names(sites: &[Site], rows: &[Row]) -> Vec<String> {
    let mut names = Vec::new();
    for row in rows {
        let name = &sites[row.site].name;
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}
/// Reports a feed page reading older posts of `sites`, unless a sync is reporting its own.
fn report_older(db: &Database, sites: Vec<String>) -> Option<Reported<'_>> {
    let mut progress = db
        .subscription_progress
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if progress.is_some() {
        return None;
    }
    *progress = Some(SyncProgress {
        sites,
        ..SyncProgress::default()
    });
    Some(Reported(db))
}
/// Ends the reported progress with its sync, also when the request running it is dropped.
struct Reported<'a>(&'a Database);
impl Drop for Reported<'_> {
    fn drop(&mut self) {
        *self
            .0
            .subscription_progress
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
    }
}
/// Only the Settings filter depends on it: a failure must not stop the feed.
async fn hits(db: &Database, sites: &[Site], saved: &[(usize, Value)]) {
    let lists = db
        .call(|c| Ok((store::searches(c)?, store::artists(c)?)))
        .await;
    let result = match lists {
        Ok((tags, artists)) => subs::record_site_hits(db, sites, &tags, &artists, saved).await,
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        eprintln!("[developer] The subscription site hits were not saved: {e}");
    }
}
/// Syncs the feed every 15 minutes, starting when the app starts.
/// The first sync waits a full period: at launch it would read every search at once while the
/// gallery loads, and opening the feed syncs anyway.
fn sync_schedule() -> tokio::time::Interval {
    let mut interval =
        tokio::time::interval_at(tokio::time::Instant::now() + SYNC_EVERY, SYNC_EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}
pub(crate) async fn watch(db: Database) {
    let mut interval = sync_schedule();
    loop {
        interval.tick().await;
        sync(&db, &Transport::default(), true).await;
    }
}

#[cfg(test)]
mod tests;
