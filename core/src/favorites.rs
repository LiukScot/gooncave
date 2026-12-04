use crate::{
    booru_engines as engines, booru_favorites as remote,
    booru_http::Transport,
    boorus::{self, Site},
    db::{Database, OWNER_ID},
    library, Error, Result,
};
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, SystemTime},
};
use tokio::sync::{watch, Notify};

use crate::favorite_library::{import, remove_local, Imported};

mod actions;
mod site_sync;
pub(crate) use {actions::*, site_sync::*};
/// How far a sync reads each site's favorites.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    /// Every page; with `delete_missing`, also removes copies the site no longer lists.
    Full { delete_missing: bool },
    /// Stops at the first page whose posts are all already in the library.
    Short,
}
const FIRST_FULL_SYNC: Duration = Duration::from_secs(30);
const FULL_SYNC_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const SHORT_SYNC_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// When a choice is written: now, or just after the one it replaces, so a choice another device
/// made with a clock ahead of this one cannot outlive it.
const CHOSEN_AT: &str = "max(strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ', favorite_choices.changed_at, '+0.001 seconds'))";
/// Records that the person unfavorited (`true`) or favorited (`false`) a post, so automatic
/// favoriting never adds back a post the person removed. A removed post is also no longer owed
/// an import, or the next start would favorite it again.
pub(crate) fn decline(
    c: &rusqlite::Connection,
    site: &str,
    id: &str,
    declined: bool,
) -> Result<()> {
    if declined {
        set_pending(c, site, id, false)?;
    }
    let choice = if declined { "removed" } else { "favorite" };
    c.execute(
        &format!("INSERT INTO favorite_choices (user_id,site_id,remote_id,choice,changed_at) VALUES (?1,?2,?3,?4,{}) ON CONFLICT DO UPDATE SET choice=excluded.choice, changed_at={CHOSEN_AT}", library::NOW),
        params![OWNER_ID, site, id, choice],
    )?;
    Ok(())
}
/// Takes the choice another device made, unless this device has a later one.
pub(crate) fn take_choice(
    c: &rusqlite::Connection,
    site: &str,
    id: &str,
    choice: &str,
    at: &str,
) -> Result<()> {
    // Two devices can choose in the same millisecond: both keep the same one.
    c.execute(
        "INSERT INTO favorite_choices (user_id,site_id,remote_id,choice,changed_at) VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT DO UPDATE SET choice=excluded.choice, changed_at=excluded.changed_at
         WHERE (excluded.changed_at, excluded.choice) > (favorite_choices.changed_at, favorite_choices.choice)",
        params![OWNER_ID, site, id, choice, at],
    )?;
    let taken: bool = c.query_row(
        "SELECT choice=?4 AND changed_at=?5 FROM favorite_choices WHERE user_id=?1 AND site_id=?2 AND remote_id=?3",
        params![OWNER_ID, site, id, choice, at],
        |r| r.get(0),
    )?;
    if taken && choice == "removed" {
        // An import asked for before the removal would favorite the post again.
        c.execute(
            "DELETE FROM pending_favorites WHERE user_id=?1 AND site_id=?2 AND remote_id=?3 AND requested_at<?4",
            params![OWNER_ID, site, id, at],
        )?;
    }
    Ok(())
}
/// The posts of `site` among `ids` that the person unfavorited.
pub(crate) fn declined(
    c: &rusqlite::Connection,
    site: &str,
    ids: &[String],
) -> Result<HashSet<String>> {
    let mut statement = c.prepare_cached(
        "SELECT 1 FROM favorite_choices WHERE user_id=?1 AND site_id=?2 AND remote_id=?3 AND choice<>'favorite'",
    )?;
    let mut found = HashSet::new();
    for id in ids {
        if statement.exists(params![OWNER_ID, site, id])? {
            found.insert(id.clone());
        }
    }
    Ok(found)
}
/// Whether the person removed the post and has not favorited it since, here or on the site.
pub(crate) fn removed(c: &rusqlite::Connection, site: &str, id: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM favorite_choices WHERE user_id=?1 AND site_id=?2 AND remote_id=?3 AND choice='removed')",
        params![OWNER_ID, site, id],
        |r| r.get(0),
    )?)
}
/// Whether the person made `choice` since `since`, here or on another device: after the site
/// listed its favorites, so the list does not show it yet.
async fn chosen_since(
    db: &Database,
    site: &Site,
    id: &str,
    choice: &'static str,
    since: &str,
) -> Result<bool> {
    let (site, id, since) = (site.id.clone(), id.to_owned(), since.to_owned());
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM favorite_choices WHERE user_id=?1 AND site_id=?2 AND remote_id=?3 AND choice=?4 AND changed_at>=?5)",
            params![OWNER_ID, site, id, choice, since],
            |r| r.get(0),
        )?)
    })
    .await
}
/// Whether a favorite of the file `f.path` was removed but its link is still here, as when the
/// file could not be deleted: removing the favorite again deletes the file. `?2` is the owner.
pub(crate) const AWAITS_DELETION: &str =
    "EXISTS(SELECT 1 FROM favorite_items fav
        JOIN user_booru_sites s ON s.user_id = fav.user_id AND fav.provider = COALESCE(s.preset_key, s.id)
        JOIN favorite_choices chosen ON chosen.user_id = fav.user_id AND chosen.site_id = s.id
            AND chosen.remote_id = fav.remote_id
        WHERE fav.user_id = ?2 AND fav.file_path = f.path AND chosen.choice = 'removed')";
/// Records that the site lists `posts` as favorites again, after each was removed. `listed` is
/// when the page was asked for: a later removal is not on it yet.
async fn mark_refavorited(
    db: &Database,
    site: &Site,
    posts: &[Value],
    listed: String,
) -> Result<()> {
    // The import of the page reports an invalid ID.
    let ids: Vec<_> = posts
        .iter()
        .filter_map(|post| engines::id(&post["remoteId"]).ok())
        .collect();
    let (site, ids) = (site.id.clone(), json!(ids).to_string());
    db.call(move |c| {
        c.execute(
            &format!(
                "UPDATE favorite_choices SET choice='refavorited', changed_at={CHOSEN_AT}
                 WHERE user_id=?1 AND site_id=?2 AND choice='removed' AND changed_at<?3
                   AND remote_id IN (SELECT value FROM json_each(?4))"
            ),
            params![OWNER_ID, site, listed, ids],
        )?;
        Ok(())
    })
    .await
}
/// Records (`true`) or clears (`false`) a favorite whose local import is still owed.
fn set_pending(c: &rusqlite::Connection, site: &str, id: &str, pending: bool) -> Result<()> {
    if pending {
        c.execute(
            &format!("INSERT INTO pending_favorites (user_id,site_id,remote_id,requested_at) VALUES (?1,?2,?3,{}) ON CONFLICT DO NOTHING", library::NOW),
            params![OWNER_ID, site, id],
        )?;
    } else {
        c.execute(
            "DELETE FROM pending_favorites WHERE user_id=?1 AND site_id=?2 AND remote_id=?3",
            params![OWNER_ID, site, id],
        )?;
    }
    Ok(())
}
/// Whether the person still wants a favorite whose import is owed: removing it clears the record.
async fn is_pending(db: &Database, site: &str, id: &str) -> Result<bool> {
    let (site, id) = (site.to_owned(), id.to_owned());
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_favorites WHERE user_id=?1 AND site_id=?2 AND remote_id=?3)",
            params![OWNER_ID, site, id],
            |r| r.get(0),
        )?)
    })
    .await
}
/// Imports an owed favorite. `None` when the person removed it meanwhile.
async fn import_pending<'a>(
    db: &'a Database,
    t: &Transport,
    site: &Site,
    id: &str,
) -> Result<Option<Imported<'a>>> {
    import(db, t, site, id, None, || is_pending(db, &site.id, id)).await
}
pub(crate) struct Job {
    state: Mutex<Value>,
    pending: Mutex<Option<(Vec<Site>, Mode)>>,
    ready: Notify,
    /// Notified when the person starts a sync, not when an automatic one does.
    pub(crate) started: Notify,
    cancel: watch::Sender<bool>,
    pub(crate) changes: Mutex<HashMap<(String, String), bool>>,
    pub(crate) writes: tokio::sync::Mutex<()>,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            state: Mutex::new(
                json!({"status":"idle","message":"Idle","startedAt":null,"updatedAt":now(),"progress":null,"results":[]}),
            ),
            pending: Mutex::new(None),
            ready: Notify::new(),
            started: Notify::new(),
            cancel: watch::channel(false).0,
            changes: Mutex::new(HashMap::new()),
            writes: tokio::sync::Mutex::new(()),
        }
    }
}
fn now() -> String {
    library::iso_millis(std::time::SystemTime::now())
}
impl Job {
    pub(crate) fn mark_removed(&self, provider: String, id: &str, removed: bool) -> Result<()> {
        let running = self.state()?["status"] == "running";
        let mut changes = self
            .changes
            .lock()
            .map_err(|_| Error::Storage("Favorites change lock poisoned.".into()))?;
        if running {
            changes.insert((provider, id.to_owned()), removed);
        } else {
            changes.remove(&(provider, id.to_owned()));
        }
        Ok(())
    }
    pub(crate) fn state(&self) -> Result<Value> {
        Ok(self
            .state
            .lock()
            .map_err(|_| Error::Storage("Favorites state lock poisoned.".into()))?
            .clone())
    }
    fn update(&self, operation: impl FnOnce(&mut Value)) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| Error::Storage("Favorites state lock poisoned.".into()))?;
        operation(&mut state);
        state["updatedAt"] = json!(now());
        Ok(())
    }
}
pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/favorites/sync/status", get(status))
        .route("/favorites/sync", post(start))
        .route("/favorites/sync/cancel", post(cancel))
        .route("/explore/favorite", post(favorite))
        .route("/explore/unfavorite", post(unfavorite))
}
async fn status(State(db): State<Database>) -> Result<Json<Value>> {
    Ok(Json(db.favorites.state()?))
}
fn body(
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Value> {
    let Json(v) = p.map_err(|_| Error::Invalid("Send a valid JSON object.".into()))?;
    if !v.is_object() {
        return Err(Error::Invalid("Send a JSON object.".into()));
    }
    Ok(v)
}
/// The providers a sync was asked for: every one when the field is absent, otherwise 1 to 32
/// site or provider IDs.
fn wanted_providers(providers: Option<&Value>) -> Result<Option<HashSet<String>>> {
    match providers {
        None => Ok(None),
        Some(Value::Array(values)) if !values.is_empty() && values.len() <= 32 => values
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 100)
                    .map(str::to_owned)
                    .ok_or_else(|| Error::Invalid("Choose valid provider IDs.".into()))
            })
            .collect::<Result<HashSet<_>>>()
            .map(Some),
        _ => Err(Error::Invalid("Choose between 1 and 32 providers.".into())),
    }
}
/// The enabled sites a sync runs on: those `wanted` names, by site or provider ID, or without
/// a choice every site whose credentials allow it. An error when a wanted site is gone or no
/// site is left.
fn chosen_sites(all: Vec<Site>, wanted: Option<&HashSet<String>>) -> Result<Vec<Site>> {
    let named =
        |s: &Site, ids: &HashSet<String>| ids.contains(&s.id) || ids.contains(&remote::provider(s));
    if let Some(wanted) = wanted {
        if wanted.iter().any(|id| {
            !all.iter()
                .any(|s| &s.id == id || &remote::provider(s) == id)
        }) {
            return Err(Error::Invalid(
                "A selected site no longer exists. Reload Accounts.".into(),
            ));
        }
    }
    let sites = all
        .into_iter()
        .filter(|s| {
            s.enabled
                && remote::supported(&s.engine)
                && wanted.map_or_else(|| remote::require(s, false).is_ok(), |ids| named(s, ids))
        })
        .collect::<Vec<_>>();
    if sites.is_empty() {
        return Err(Error::Invalid(
            "Add and enable an account that supports favorites, then save its credentials in Accounts.".into(),
        ));
    }
    Ok(sites)
}
async fn start(
    State(db): State<Database>,
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let v = body(p)?;
    if v.get("deleteMissing").is_some_and(|v| !v.is_boolean()) {
        return Err(Error::Invalid(
            "deleteMissing must be true or false.".into(),
        ));
    }
    let wanted = wanted_providers(v.get("providers"))?;
    let sites = chosen_sites(boorus::sites(&db).await?, wanted.as_ref())?;
    for site in &sites {
        remote::require(site, false)?;
    }
    let begun = begin(
        &db,
        sites,
        Mode::Full {
            delete_missing: v["deleteMissing"].as_bool().unwrap_or(false),
        },
    )?;
    if begun["status"] == "started" {
        db.favorites.started.notify_one();
    }
    Ok(Json(begun))
}
fn begin(db: &Database, sites: Vec<Site>, mode: Mode) -> Result<Value> {
    let mut pending = db
        .favorites
        .pending
        .lock()
        .map_err(|_| Error::Storage("Favorites queue lock poisoned.".into()))?;
    if db.favorites.state()?["status"] == "running" {
        return Ok(json!({"status":"busy","state":db.favorites.state()?}));
    }
    db.favorites.cancel.send_replace(false);
    db.favorites
        .changes
        .lock()
        .map_err(|_| Error::Storage("Favorites change lock poisoned.".into()))?
        .clear();
    db.favorites.update(|s|*s=json!({"status":"running","message":"Fetching favorites","startedAt":now(),"updatedAt":now(),"progress":{"providers":[]},"results":[]}))?;
    *pending = Some((sites, mode));
    db.favorites.ready.notify_one();
    Ok(json!({"status":"started","state":db.favorites.state()?}))
}
/// Asks a running sync to stop; whether one was running.
pub(crate) fn cancel_running(db: &Database) -> Result<bool> {
    let running = db.favorites.state()?["status"] == "running";
    if running {
        db.favorites.cancel.send_replace(true);
    }
    Ok(running)
}
async fn cancel(State(db): State<Database>) -> Result<Json<Value>> {
    let running = cancel_running(&db)?;
    Ok(Json(
        json!({"status":if running {"cancelling"}else{"idle"},"state":db.favorites.state()?}),
    ))
}
pub(crate) async fn watch(db: Database) {
    let transport = Transport::default();
    tokio::join!(
        resume_pending(&db, &transport),
        queue(db.clone()),
        schedule(db.clone())
    );
}
#[cfg(test)]
mod tests;
