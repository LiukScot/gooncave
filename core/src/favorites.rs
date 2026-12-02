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
    let wanted = match v.get("providers") {
        None => None,
        Some(Value::Array(values)) if !values.is_empty() && values.len() <= 32 => Some(
            values
                .iter()
                .map(|v| {
                    v.as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 100)
                        .map(str::to_owned)
                        .ok_or_else(|| Error::Invalid("Choose valid provider IDs.".into()))
                })
                .collect::<Result<HashSet<_>>>()?,
        ),
        _ => return Err(Error::Invalid("Choose between 1 and 32 providers.".into())),
    };
    let all = boorus::sites(&db).await?;
    if let Some(ref wanted) = wanted {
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
                && (wanted.is_some() || remote::require(s, false).is_ok())
                && wanted
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&s.id) || ids.contains(&remote::provider(s)))
        })
        .collect::<Vec<_>>();
    if sites.is_empty() {
        return Err(Error::Invalid(
            "Add and enable an account that supports favorites, then save its credentials in Accounts.".into(),
        ));
    }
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
/// When the automatic syncs are next due, on the wall clock so a device that slept catches up on wake.
struct Schedule {
    full: SystemTime,
    short: SystemTime,
}
impl Schedule {
    fn new(now: SystemTime) -> Self {
        Self {
            full: now + FIRST_FULL_SYNC,
            short: now + SHORT_SYNC_INTERVAL,
        }
    }
    /// The sync due at `now`, if any, and when the next ones are due after it.
    fn take(&mut self, now: SystemTime) -> Option<Mode> {
        if now >= self.full {
            self.full = now + FULL_SYNC_INTERVAL;
            self.short = now + SHORT_SYNC_INTERVAL;
            Some(Mode::Full {
                delete_missing: false,
            })
        } else if now >= self.short {
            self.short = now + SHORT_SYNC_INTERVAL;
            Some(Mode::Short)
        } else {
            None
        }
    }
}
/// Syncs the sites with automatic sync on: a full sync shortly after start and once a day, a short one every 15 minutes.
async fn schedule(db: Database) {
    let mut schedule = Schedule::new(SystemTime::now());
    loop {
        // Short naps instead of one long sleep: the monotonic clock stops while the device sleeps.
        tokio::time::sleep(Duration::from_secs(10)).await;
        if let Some(mode) = schedule.take(SystemTime::now()) {
            if let Err(error) = sync_automatic(&db, mode).await {
                eprintln!("Automatic favorites sync failed to start: {error}");
            }
        }
    }
}
/// Starts a full sync of every site with an account, whatever its automatic sync setting: posts
/// that lost their library link must come back, and the next scheduled one may be a day away.
/// Sites read through the shared browser window are left to their own schedule, so a repair does
/// not queue their pages ahead of the reader's own.
pub(crate) async fn sync_now(db: &Database) -> Result<()> {
    let sites = boorus::sites(db)
        .await?
        .into_iter()
        .filter(|s| {
            s.enabled
                && remote::require(s, false).is_ok()
                && boorus::browser_site(&s.engine, &s.base).is_none()
        })
        .collect::<Vec<_>>();
    if !sites.is_empty() {
        begin(
            db,
            sites,
            Mode::Full {
                delete_missing: false,
            },
        )?;
    }
    Ok(())
}
/// Starts `mode` for the sites with automatic sync on; a sync already running makes it skip this turn.
pub(crate) async fn sync_automatic(db: &Database, mode: Mode) -> Result<()> {
    let sites = boorus::sites(db)
        .await?
        .into_iter()
        .filter(|s| {
            s.enabled
                && s.public["siteAutoSyncMidnight"] == true
                && remote::require(s, false).is_ok()
        })
        .collect::<Vec<_>>();
    if !sites.is_empty() {
        begin(db, sites, mode)?;
    }
    Ok(())
}
async fn queue(db: Database) {
    loop {
        db.favorites.ready.notified().await;
        let pending = match db.favorites.pending.lock() {
            Ok(mut p) => p.take(),
            Err(_) => {
                eprintln!("Favorites queue lock poisoned");
                return;
            }
        };
        let Some((sites, mode)) = pending else {
            continue;
        };
        let mut cancelled = db.favorites.cancel.subscribe();
        let transport = Transport::default();
        let mut finished = false;
        let result = if *cancelled.borrow() {
            Err(Error::Invalid(
                "Favorites sync cancelled. Imported files were kept.".into(),
            ))
        } else {
            tokio::select! {result=sync(&db,&transport,sites,mode)=>{finished=true;result},_=cancelled.changed()=>Err(Error::Invalid("Favorites sync cancelled. Imported files were kept.".into()))}
        };
        // Account errors still finish the sync; only a cancelled one leaves the policy alone.
        if finished {
            crate::duplicate_policy::notify(&db, "favorites-sync-completed").await;
        }
        // After the sync, so its page requests do not compete with the downloads'.
        if let Err(error) = crate::site_tags::refresh_waiting(&db, Transport::default()).await {
            eprintln!("[developer] The tag refresh after a favorites sync did not start: {error}");
        }
        if let Err(error) = db.favorites.update(|s| {
            s["status"] = json!(if result.is_ok() { "done" } else { "error" });
            s["message"] =
                json!(result.map_or_else(|e| e.to_string(), |_| "Favorites sync complete".into()));
        }) {
            eprintln!("Cannot report favorites sync: {error}");
        }
    }
}
fn progress(site: &Site) -> Value {
    json!({"provider":remote::provider(site),"siteName":site.name,"stage":"fetching","fetched":0,"total":0,"processed":0,"added":0,"removed":0,"skipped":0,"errors":[]})
}
async fn sync(db: &Database, t: &Transport, sites: Vec<Site>, mode: Mode) -> Result<()> {
    let mut failed = false;
    for site in sites {
        let mut p = progress(&site);
        let result = sync_site(db, t, &site, mode, &mut p).await;
        if let Err(error) = result {
            failed = true;
            p["stage"] = json!("error");
            p["errors"]
                .as_array_mut()
                .unwrap()
                .push(json!(error.to_string()));
        } else {
            p["stage"] = json!("done");
        }
        db.favorites.update(|s| {
            s["results"].as_array_mut().unwrap().push(p.clone());
            s["progress"]["providers"] = json!([p]);
        })?;
    }
    if failed {
        Err(Error::Invalid(
            "Some favorites could not be imported. Check the account errors and retry.".into(),
        ))
    } else {
        Ok(())
    }
}
/// Whether every post in `posts` already has its file in the library.
async fn all_saved(db: &Database, site: &Site, posts: &[Value]) -> Result<bool> {
    let provider = remote::provider(site);
    let ids = posts
        .iter()
        .map(|post| engines::id(&post["remoteId"]))
        .collect::<Result<Vec<_>>>()?;
    db.call(move |c| {
        let mut statement = c.prepare_cached("SELECT EXISTS (SELECT 1 FROM favorite_items fav JOIN files ON files.path=fav.file_path WHERE fav.user_id=?1 AND fav.provider=?2 AND fav.remote_id=?3)")?;
        for id in ids {
            if !statement.query_row(params![OWNER_ID, provider, id], |r| r.get::<_, bool>(0))? {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await
}
/// Every post the site lists as a favorite now, read without importing anything.
async fn listed_ids(t: &Transport, site: &Site) -> Result<HashSet<String>> {
    let mut ids = HashSet::new();
    let mut cursor = None;
    let mut cursors = HashSet::new();
    for n in 1..=remote::PAGE_LIMIT {
        let (posts, next) = remote::page(t, site, n, cursor).await?;
        let done = if site.engine == "furaffinity" {
            next.is_none()
        } else {
            posts.len() < remote::PAGE_SIZE
        };
        let before = ids.len();
        for post in &posts {
            ids.insert(engines::id(&post["remoteId"])?);
        }
        if done {
            return Ok(ids);
        }
        let repeated = next
            .as_ref()
            .is_some_and(|url| !cursors.insert(url.to_string()));
        if repeated || ids.len() == before {
            return Err(Error::Remote(
                "The favorites page repeated. Sync stopped safely.".into(),
            ));
        }
        cursor = next;
    }
    Err(Error::Remote(
        "Favorites exceeded the safe pagination limit. Sync stopped safely.".into(),
    ))
}
/// Removes the favorites the site no longer lists, except those added since the sync `started`.
async fn remove_missing(
    db: &Database,
    t: &Transport,
    site: &Site,
    seen: &HashSet<String>,
    started: &str,
    p: &mut Value,
) -> Result<()> {
    let mut missing = Vec::new();
    let mut after = String::new();
    loop {
        let provider = remote::provider(site);
        let cursor = after.clone();
        let items=db.call(move|c|{let mut s=c.prepare("SELECT remote_id FROM favorite_items WHERE user_id=?1 AND provider=?2 AND remote_id>?3 ORDER BY remote_id LIMIT 100")?;let rows=s.query_map(params![OWNER_ID,provider,cursor],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(rows)}).await?;
        if items.is_empty() {
            break;
        }
        after = items.last().unwrap().clone();
        missing.extend(items.into_iter().filter(|id| !seen.contains(id)));
    }
    if missing.is_empty() {
        return Ok(());
    }
    // Pages are read by number while files download: a favorite removed meanwhile moves every
    // later post up one page, and one is never seen. Only what a second, quick listing also lacks
    // is gone.
    let listed = listed_ids(t, site).await?;
    for id in missing.into_iter().filter(|id| !listed.contains(id)) {
        let _guard = db.favorites.writes.lock().await;
        let added = db
            .favorites
            .changes
            .lock()
            .map_err(|_| Error::Storage("Favorites change lock poisoned.".into()))?
            .get(&(remote::provider(site), id.clone()))
            == Some(&false)
            || chosen_since(db, site, &id, "favorite", started).await?;
        if added {
            continue;
        }
        remove_local(db, site, &id).await?;
        p["removed"] = json!(p["removed"].as_u64().unwrap() + 1);
    }
    Ok(())
}
async fn sync_site(
    db: &Database,
    t: &Transport,
    site: &Site,
    mode: Mode,
    p: &mut Value,
) -> Result<()> {
    let delete_missing = mode
        == Mode::Full {
            delete_missing: true,
        };
    let started = library::iso_millis(SystemTime::now());
    let mut cursor = None;
    let mut cursors = HashSet::new();
    let mut seen = HashSet::new();
    // A post that is gone or is not media is listed, but asks for no retry and holds up nothing.
    let mut retry = false;
    for n in 1..=remote::PAGE_LIMIT {
        let listed = library::iso_millis(SystemTime::now());
        let (posts, next) = remote::page(t, site, n, cursor).await?;
        mark_refavorited(db, site, &posts, listed.clone()).await?;
        if mode == Mode::Short && all_saved(db, site, &posts).await? {
            return Ok(());
        }
        let done = if site.engine == "furaffinity" {
            next.is_none()
        } else {
            posts.len() < remote::PAGE_SIZE
        };
        if let Some(ref url) = next {
            if !cursors.insert(url.to_string()) {
                return Err(Error::Remote(
                    "The favorites page repeated. Sync stopped safely.".into(),
                ));
            }
        }
        let mut fresh = 0;
        let added_before = p["added"].as_u64();
        for post in posts {
            let id = engines::id(&post["remoteId"])?;
            if !seen.insert(id.clone()) {
                continue;
            }
            fresh += 1;
            p["fetched"] = json!(seen.len());
            p["total"] = json!(seen.len());
            p["stage"] = json!("downloading");
            {
                let kept = || async {
                    Ok(db
                        .favorites
                        .changes
                        .lock()
                        .map_err(|_| Error::Storage("Favorites change lock poisoned.".into()))?
                        .get(&(remote::provider(site), id.clone()))
                        != Some(&true)
                        && !chosen_since(db, site, &id, "removed", &listed).await?)
                };
                match import(db, t, site, &id, Some(post), kept).await {
                    Ok(imported) => {
                        let added = imported.as_ref().is_some_and(|imported| imported.added);
                        if let Some(imported) = imported.filter(|imported| imported.added) {
                            if let Err(error) =
                                crate::originals::free_imported_favorite(db, &imported.file_id)
                                    .await
                            {
                                eprintln!("Cannot free the original of favorite {id}: {error}");
                            }
                        }
                        let field = if added { "added" } else { "skipped" };
                        p[field] = json!(p[field].as_u64().unwrap() + 1);
                    }
                    Err(error) => {
                        retry |= !crate::favorite_library::cannot_save(&error);
                        let errors = p["errors"].as_array_mut().unwrap();
                        if errors.len() < 100 {
                            errors.push(json!(format!("Post {id}: {error}")));
                        }
                    }
                }
            }
            p["processed"] = json!(seen.len());
            db.favorites.update(|s| {
                s["message"] = json!(format!("{}: importing favorites", site.name));
                s["progress"]["providers"] = json!([p]);
            })?;
        }
        // Favorites come newest first, so a page that added nothing ends a short sync even when
        // it holds a post that cannot be saved.
        let quiet = mode == Mode::Short && p["added"].as_u64() == added_before;
        if done || quiet {
            if delete_missing && !retry {
                p["stage"] = json!("deleting");
                remove_missing(db, t, site, &seen, &started, p).await?;
            }
            return if !retry {
                Ok(())
            } else {
                Err(Error::Remote(
                    "Some files could not be saved. Retry sync to import them.".into(),
                ))
            };
        }
        if fresh == 0 {
            return Err(Error::Remote(
                "The favorites page repeated. Sync stopped safely.".into(),
            ));
        }
        cursor = next;
    }
    Err(Error::Remote(
        "Favorites exceeded the safe pagination limit. Sync stopped safely.".into(),
    ))
}
async fn action_site(db: &Database, v: &Value) -> Result<(Site, String)> {
    let site_id = v["siteId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 100)
        .ok_or_else(|| Error::Invalid("Choose a site.".into()))?;
    let id = engines::id(&v["remoteId"])
        .map_err(|_| Error::Invalid("Choose a valid post ID.".into()))?;
    let site = boorus::site(db, site_id.into())
        .await?
        .ok_or_else(|| Error::Invalid("Site not found. Reload Accounts.".into()))?;
    remote::require(&site, true)?;
    Ok((site, id))
}
/// The site-side and bookkeeping half of a favorite; the local import follows it.
async fn apply_favorite(db: &Database, t: &Transport, site: &Site, id: &str) -> Result<()> {
    remote::set(t, site, id, true).await?;
    crate::subscription_feed::set_favorited(db, &site.id, id, true).await?;
    let (key, post) = (site.id.clone(), id.to_owned());
    db.call(move |c| decline(c, &key, &post, false)).await?;
    db.favorites
        .mark_removed(remote::provider(site), id, false)?;
    Ok(())
}
/// Finishes the favorites that were requested but whose import never completed, for instance
/// because the app closed right after the tap. A failure keeps the row for the next start,
/// unless no later try can work: the site deleted the post, or it has no file to save.
pub(crate) async fn resume_pending(db: &Database, t: &Transport) {
    let rows = db
        .call(|c| {
            let mut statement = c.prepare(
                "SELECT site_id,remote_id FROM pending_favorites WHERE user_id=?1 ORDER BY requested_at",
            )?;
            let rows = statement
                .query_map(params![OWNER_ID], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("Cannot read the favorites waiting to be imported: {error}");
            return;
        }
    };
    for (site_id, id) in rows {
        if let Err(error) = resume_one(db, t, &site_id, &id).await {
            eprintln!("Cannot finish favorite {id} on {site_id}: {error}");
        }
    }
}
async fn resume_one(db: &Database, t: &Transport, site_id: &str, id: &str) -> Result<()> {
    let writes = db.favorites.writes.lock().await;
    // The person removed it since the list was read.
    if !is_pending(db, site_id, id).await? {
        return Ok(());
    }
    // Held until the record is cleared, so a new request for the same post keeps its own.
    let _imported;
    // The site was removed from Accounts: nothing left to finish.
    if let Some(site) = boorus::site(db, site_id.into()).await? {
        let applied = apply_favorite(db, t, &site, id).await;
        drop(writes);
        let finished = match applied {
            Ok(()) => import_pending(db, t, &site, id).await,
            Err(error) => Err(error),
        };
        match finished {
            Ok(None) => return Ok(()),
            Ok(imported) => _imported = imported,
            Err(error)
                if matches!(error, Error::Gone(_))
                    || crate::favorite_library::cannot_save(&error) =>
            {
                eprintln!("Favorite {id} on {site_id} is not tried again: {error}");
            }
            Err(error) => return Err(error),
        }
    }
    let (key, post) = (site_id.to_owned(), id.to_owned());
    db.call(move |c| set_pending(c, &key, &post, false)).await
}
async fn favorite(
    State(db): State<Database>,
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let v = body(p)?;
    let (site, id) = action_site(&db, &v).await?;
    if v.get("autoVote").is_some_and(|v| !v.is_boolean()) {
        return Err(Error::Invalid("autoVote must be true or false.".into()));
    }
    if let Some(raw) = v.get("fileUrl") {
        let raw = raw
            .as_str()
            .filter(|s| s.len() <= 5000)
            .ok_or_else(|| Error::Invalid("Invalid file address.".into()))?;
        if !raw.starts_with("/explore/media/") {
            crate::booru_http::url(raw)?;
        }
    }
    let writes = db.favorites.writes.lock().await;
    let t = Transport::default();
    // A favorite already owed from an earlier tap stays owed whatever this one does.
    let owed = is_pending(&db, &site.id, &id).await?;
    let (key, post) = (site.id.clone(), id.clone());
    db.call(move |c| set_pending(c, &key, &post, true)).await?;
    if let Err(error) = apply_favorite(&db, &t, &site, &id).await {
        // The site was never asked, or refused: this tap leaves nothing to finish later.
        if !owed {
            let (key, post) = (site.id.clone(), id.clone());
            db.call(move |c| set_pending(c, &key, &post, false)).await?;
        }
        return Err(error);
    }
    drop(writes);
    // Resolve media from the authenticated post, never from an arbitrary client-supplied URL.
    let imported = import_pending(&db, &t, &site, &id).await.map_err(|error| {
        eprintln!("[developer] Favorite {id} on {} could not be imported: {error}", site.id);
        Error::Remote("The remote favorite was saved, but its local copy could not be imported. It will be retried when the app next starts, or use Sync favorites in Accounts.".into())
    })?;
    let Some(Imported {
        file_id,
        writes: _writes,
        ..
    }) = imported
    else {
        return Err(Error::Gone(
            "This favorite was removed while its file was downloading.".into(),
        ));
    };
    let (key, post) = (site.id.clone(), id.clone());
    db.call(move |c| set_pending(c, &key, &post, false)).await?;
    let vote_error = if v["autoVote"] == true {
        crate::booru_votes::set(&t, &site, &id, 1)
            .await
            .err()
            .map(|error| error.to_string())
    } else {
        None
    };
    Ok(Json(
        json!({"ok":true,"fileId":file_id,"voteError":vote_error}),
    ))
}
async fn unfavorite(
    State(db): State<Database>,
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let v = body(p)?;
    let (site, id) = action_site(&db, &v).await?;
    let _guard = db.favorites.writes.lock().await;
    let (key, post) = (site.id.clone(), id.clone());
    db.call(move |c| set_pending(c, &key, &post, false)).await?;
    remote::set(&Transport::default(), &site, &id, false).await?;
    crate::subscription_feed::set_favorited(&db, &site.id, &id, false).await?;
    let (key, post) = (site.id.clone(), id.clone());
    db.call(move |c| decline(c, &key, &post, true)).await?;
    db.favorites
        .mark_removed(remote::provider(&site), &id, true)?;
    let removed = remove_local(&db, &site, &id).await?;
    Ok(Json(json!({"ok":true,"removedLocalFile":removed})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::booru_http::allows_local_sites;
    use crate::library::NOW;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    async fn request(db: &Database, method: &str, path: &str, v: Value) -> (u16, Value) {
        let response = routes()
            .with_state(db.clone())
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(v.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
    #[test]
    fn schedule_runs_a_full_sync_after_start_then_short_ones_and_catches_up_after_sleep() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut schedule = Schedule::new(start);
        assert_eq!(schedule.take(start), None);
        let full = Some(Mode::Full {
            delete_missing: false,
        });
        assert_eq!(schedule.take(start + FIRST_FULL_SYNC), full);
        let first = start + FIRST_FULL_SYNC;
        assert_eq!(schedule.take(first + SHORT_SYNC_INTERVAL / 2), None);
        assert_eq!(
            schedule.take(first + SHORT_SYNC_INTERVAL),
            Some(Mode::Short)
        );
        // A device asleep for two days runs one full sync on wake, not one per missed turn.
        let wake = first + FULL_SYNC_INTERVAL * 2;
        assert_eq!(schedule.take(wake), full);
        assert_eq!(schedule.take(wake + Duration::from_secs(60)), None);
        assert_eq!(schedule.take(wake + SHORT_SYNC_INTERVAL), Some(Mode::Short));
    }
    #[tokio::test]
    async fn automatic_sync_starts_only_opted_in_accounts_and_skips_while_busy() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        for (id, auto) in [("auto", 1), ("manual", 0)] {
            db.call(move|c|{c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_sync_midnight,created_at,updated_at) VALUES (?1,?2,?1,'e621',?3,'fake-user','fake-key',0,1,0,?4,{NOW},{NOW})"),params![id,OWNER_ID,format!("https://{id}.example.org"),auto])?;Ok(())}).await.unwrap();
        }
        sync_automatic(&db, Mode::Short).await.unwrap();
        let queued = db.favorites.pending.lock().unwrap().clone().unwrap();
        assert_eq!(
            queued.0.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["auto"]
        );
        assert_eq!(queued.1, Mode::Short);
        assert_eq!(db.favorites.state().unwrap()["status"], "running");
        sync_automatic(
            &db,
            Mode::Full {
                delete_missing: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            db.favorites.pending.lock().unwrap().as_ref().unwrap().1,
            Mode::Short
        );
    }
    #[tokio::test]
    async fn short_sync_stops_at_the_first_page_already_in_the_library() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let requests = std::sync::Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                // A full page, so a full sync would read the next one.
                let posts = (1..=remote::PAGE_SIZE)
                    .map(|id| json!({"id":id,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}))
                    .collect::<Vec<_>>();
                async move { Json(json!({ "posts": posts })) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let size = remote::PAGE_SIZE;
        db.call(move |c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            for id in 1..=size {
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,?2,'LOCAL',?3,1,{NOW},?1,'IMAGE',{NOW},{NOW})"), params![format!("file-{id}"), "folder", format!("favorite-{id}.png")])?;
                c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, id.to_string(), format!("favorite-{id}.png")])?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let mut progress = progress(&site);
        sync_site(
            &db,
            &Transport {
                allow_loopback: true,
            },
            &site,
            Mode::Short,
            &mut progress,
        )
        .await
        .unwrap();
        server.abort();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert_eq!(progress["added"], 0);
    }
    #[tokio::test]
    async fn short_sync_stops_after_a_page_that_adds_nothing_new() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let requests = std::sync::Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(move |query: axum::extract::RawQuery| {
                // Favorites pages ask for `fav:`; lookups of single posts do not.
                if query.0.unwrap_or_default().contains("fav%3A") {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
                // A full page, so a full sync would read the next one.
                let posts = (1..=remote::PAGE_SIZE)
                    .map(|id| json!({"id":id,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}))
                    .collect::<Vec<_>>();
                async move { Json(json!({ "posts": posts })) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut progress = progress(&site);
        // Posts without a file cannot be saved; the next page would be read for nothing.
        let result = sync_site(
            &db,
            &Transport {
                allow_loopback: true,
            },
            &site,
            Mode::Short,
            &mut progress,
        )
        .await;
        // Posts without a file can never be saved, so they ask for no retry.
        assert!(result.is_ok(), "{result:?}");
        server.abort();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert_eq!(progress["added"], 0);
    }
    #[tokio::test]
    async fn sync_does_not_restore_a_favorite_removed_after_its_page_was_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let app=axum::Router::new().route("/posts.json",axum::routing::get(||async{Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        db.favorites
            .changes
            .lock()
            .unwrap()
            .insert(("fixture".into(), "7".into()), true);
        let mut progress = progress(&site);
        let result = sync_site(
            &db,
            &Transport {
                allow_loopback: true,
            },
            &site,
            Mode::Full {
                delete_missing: false,
            },
            &mut progress,
        )
        .await;
        server.abort();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(progress["skipped"], 1);
        assert_eq!(progress["added"], 0);
    }
    #[tokio::test]
    async fn a_removed_favorite_whose_file_stays_can_be_removed_again_or_favorited_on_the_site() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let app = axum::Router::new()
            .route(
                "/posts.json",
                axum::routing::get(|| async {
                    Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))
                }),
            )
            .fallback(|| async { Json(json!({})) });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        library::scan(&db).await.unwrap();
        // A folder where the file should be makes its deletion fail on every system.
        let path = db.library().root.join("favorite-x-7.png");
        std::fs::create_dir(&path).unwrap();
        let saved = path.to_string_lossy().into_owned();
        let root = db.library().root.to_string_lossy().into_owned();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, base])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,path,size_bytes,mtime,sha256,media_type,location_type,created_at,updated_at) SELECT 'f',id,?1,1,{NOW},'cafe','IMAGE','LOCAL',{NOW},{NOW} FROM folders WHERE path=?2"), params![saved, root])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','7',?2,{NOW},{NOW})"), params![OWNER_ID, saved])?;
            decline(c, "fixture", "7", true)
        })
        .await
        .unwrap();
        let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
        assert!(remove_local(&db, &site, "7").await.is_err());
        let state = async || {
            db.call(|c| {
                Ok((
                    c.query_row("SELECT count(*) FROM favorite_items", [], |r| {
                        r.get::<_, i64>(0)
                    })?,
                    removed(c, "fixture", "7")?,
                    !declined(c, "fixture", &["7".to_owned()])?.is_empty(),
                ))
            })
            .await
            .unwrap()
        };
        assert_eq!(
            state().await,
            (1, true, true),
            "the link stays for a retry, but is no favorite"
        );

        // The page was asked for before the removal.
        let posts = [json!({"remoteId": "7"})];
        mark_refavorited(&db, &site, &posts, "2020-01-01T00:00:00.000Z".into())
            .await
            .unwrap();
        assert!(state().await.1);

        // The person favorited it on the site. A short sync stops at a page it already has.
        db.call(|c| {
            c.execute(
                "UPDATE favorite_choices SET changed_at='2020-01-01T00:00:00.000Z'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let t = Transport {
            allow_loopback: true,
        };
        sync_site(&db, &t, &site, Mode::Short, &mut progress(&site))
            .await
            .unwrap();
        server.abort();
        assert_eq!(
            state().await,
            (1, false, true),
            "a favorite again, which automatic favoriting still leaves alone"
        );

        // Removed again, with the file no longer blocked.
        db.call(|c| decline(c, "fixture", "7", true)).await.unwrap();
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, b"x").unwrap();
        assert!(remove_local(&db, &site, "7").await.unwrap());
        assert!(!path.exists());
        assert_eq!(state().await, (0, true, true));
    }
    #[tokio::test]
    async fn a_favorite_that_can_never_be_saved_does_not_stop_removals() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        // Post 7 has no file, as a deleted post or one the site keeps to itself.
        let app=axum::Router::new().route("/posts.json",axum::routing::get(||async{Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // Post 8 was unfavorited on the site.
        db.call(|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8','old-copy.png',{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
        let mut progress = progress(&site);
        let result = sync_site(
            &db,
            &Transport {
                allow_loopback: true,
            },
            &site,
            Mode::Full {
                delete_missing: true,
            },
            &mut progress,
        )
        .await;
        server.abort();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(progress["removed"], 1);
        let errors = progress["errors"].to_string();
        assert!(errors.contains("Post 7"), "{errors}");
        assert!(!errors.contains("Retry"), "{errors}");
    }
    #[tokio::test]
    async fn sync_follows_choices_another_device_made_after_its_page_was_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let worker = db.clone();
        // The choices arrive while the site answers: 7 was removed, 8 favorited.
        let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(move || async move {
                worker
                    .call(|c| {
                        let at = library::iso_millis(SystemTime::now());
                        take_choice(c, "fixture", "7", "removed", &at)?;
                        take_choice(c, "fixture", "8", "favorite", &at)
                    })
                    .await
                    .unwrap();
                Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        db.call(|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8','new-copy.png',{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
        let mut progress = progress(&site);
        let t = Transport {
            allow_loopback: true,
        };
        let mode = Mode::Full {
            delete_missing: true,
        };
        sync_site(&db, &t, &site, mode, &mut progress)
            .await
            .unwrap();
        server.abort();
        assert_eq!(progress["skipped"], 1, "{progress}");
        assert_eq!(progress["errors"], json!([]));
        assert_eq!(progress["removed"], 0);
        assert!(db.call(|c| removed(c, "fixture", "7")).await.unwrap());
    }
    #[tokio::test]
    async fn an_invalid_post_id_does_not_keep_the_others_removed() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        db.call(|c| {
            decline(c, "fixture", "7", true)?;
            c.execute("UPDATE favorite_choices SET changed_at='2020-01-01T00:00:00.000Z'", [])?;
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','https://example.org','fake-user','fake-key',0,1,0,{NOW},{NOW})"), [OWNER_ID])?;
            Ok(())
        })
        .await
        .unwrap();
        let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
        let posts = [json!({"remoteId": "7"}), json!({"remoteId": "../8"})];
        let listed = library::iso_millis(SystemTime::now());
        mark_refavorited(&db, &site, &posts, listed).await.unwrap();
        assert!(!db.call(|c| removed(c, "fixture", "7")).await.unwrap());
    }
    #[tokio::test]
    async fn sync_keeps_favorites_added_after_its_remote_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(|| async { Json(json!({"posts":[]})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        db.call(|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8','new-copy.png',{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
        db.favorites
            .changes
            .lock()
            .unwrap()
            .insert(("fixture".into(), "8".into()), false);
        sync_site(
            &db,
            &Transport {
                allow_loopback: true,
            },
            &site,
            Mode::Full {
                delete_missing: true,
            },
            &mut progress(&site),
        )
        .await
        .unwrap();
        db.call(|c|{assert_eq!(c.query_row("SELECT count(*) FROM favorite_items WHERE provider='fixture' AND remote_id='8'",[],|r|r.get::<_,i64>(0))?,1);Ok(())}).await.unwrap();
        server.abort();
    }
    #[tokio::test]
    async fn sync_validates_accounts_reports_busy_and_cancels_queued_work_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        assert_eq!(
            request(&db, "POST", "/favorites/sync", json!({})).await.0,
            400
        );
        db.call(|c|{c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('example',?1,'Example','e621','https://example.org','fake-user','fake-key',0,1,0,{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
        db.call(|c|{c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('browse-only',?1,'Browse only','danbooru','https://browse.example.org',0,1,1,{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
        for v in [
            json!({"providers":[]}),
            json!({"providers":["missing"]}),
            json!({"deleteMissing":"true"}),
        ] {
            assert_eq!(request(&db, "POST", "/favorites/sync", v).await.0, 400);
        }
        let (status, result) = request(&db, "POST", "/favorites/sync", json!({})).await;
        assert_eq!(status, 200);
        assert_eq!(result["status"], "started");
        assert!(!result.to_string().contains("fake-key"));
        assert_eq!(
            request(&db, "POST", "/favorites/sync", json!({})).await.1["status"],
            "busy"
        );
        assert_eq!(
            request(&db, "POST", "/favorites/sync/cancel", json!({}))
                .await
                .1["status"],
            "cancelling"
        );
        let worker = tokio::spawn(watch(db.clone()));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while db.favorites.state().unwrap()["status"] == "running" {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let state = db.favorites.state().unwrap();
        assert_eq!(state["status"], "error");
        assert!(state["message"].as_str().unwrap().contains("cancelled"));
        worker.abort();
        let _ = worker.await;

        db.call(|c| {
            c.execute(
                "UPDATE user_booru_sites SET base_url='http://127.0.0.1:1' WHERE id='example'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let (status,error)=request(&db,"POST","/explore/favorite",json!({"siteId":"example","remoteId":"7","fileUrl":"/explore/media/file.png?siteId=example&u=fake&s=fake"})).await;
        assert_eq!(status, 502, "{error}");
        assert!(!error.to_string().contains("Invalid file address"));
        db.call(|c| {
            let owed: i64 =
                c.query_row("SELECT count(*) FROM pending_favorites", [], |r| r.get(0))?;
            assert_eq!(
                owed, 0,
                "a favorite the site never accepted is not retried later"
            );
            Ok(())
        })
        .await
        .unwrap();
        let (status, _) = request(
            &db,
            "POST",
            "/explore/favorite",
            json!({"siteId":"example","remoteId":"../7"}),
        )
        .await;
        assert_eq!(status, 400);
    }
    #[tokio::test]
    async fn a_favorite_removed_while_it_waited_to_resume_is_not_added_back() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let app = axum::Router::new().fallback(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { Json(json!({})) }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, base])?;
            set_pending(c, "fixture", "7", true)?;
            decline(c, "fixture", "7", true)
        })
        .await
        .unwrap();
        // Its row was read before the person unfavorited the post, which deleted it.
        resume_one(
            &db,
            &Transport {
                allow_loopback: true,
            },
            "fixture",
            "7",
        )
        .await
        .unwrap();
        server.abort();
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        let still_declined = db
            .call(|c| declined(c, "fixture", &["7".to_owned()]))
            .await
            .unwrap();
        assert!(still_declined.contains("7"));
    }
    #[tokio::test]
    async fn a_favorite_whose_import_did_not_finish_stays_owed_and_is_asked_to_the_site_again() {
        const PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xff, 0xff, 0x3f, 0x00, 0x05, 0xfe, 0x02, 0xfe, 0xa7, 0x35, 0x81,
            0x84, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let file_url = format!("{base}/file.png");
        let app = axum::Router::new()
            .route(
                "/favorites.json",
                axum::routing::post(|| async { Json(json!({})) }),
            )
            .route("/file.png", axum::routing::get(|| async { PNG }))
            .route(
                "/posts/7.json",
                axum::routing::get(move || {
                    let url = file_url.clone();
                    async move {
                        Json(
                            json!({"id":7,"file":{"url":url,"ext":"png","width":1,"height":1},
                            "preview":{"url":url},"score":{"total":1},"tags":{"general":["x"]},
                            "pools":[],"relationships":{}}),
                        )
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let site_base = base.clone();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, site_base])?;
            set_pending(c, "fixture", "7", true)
        })
        .await
        .unwrap();
        resume_pending(
            &db,
            &Transport {
                allow_loopback: true,
            },
        )
        .await;
        server.abort();
        db.call(|c| {
            let saved: i64 = c.query_row(
                "SELECT count(*) FROM favorite_items WHERE remote_id='7'",
                [],
                |r| r.get(0),
            )?;
            let owed: i64 =
                c.query_row("SELECT count(*) FROM pending_favorites", [], |r| r.get(0))?;
            // The fixture's media address is loopback, which the import refuses: the favorite stays owed.
            assert_eq!((saved, owed), (0, 1));
            Ok(())
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn a_favorite_hidden_by_a_removal_between_two_pages_is_not_removed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let post = |id: usize| json!({"id":id,"file":{"url":null},"tags":{},"pools":[],"relationships":{}});
        // Post 1 is unfavorited on the site after the first page is read, so 51 moves to page 1
        // and the second page starts at 52.
        let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(
                move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
                    let first = asked.fetch_add(1, Ordering::SeqCst) == 0;
                    async move {
                        let ids = match (q["page"].as_str(), first) {
                            ("1", true) => 1..=50,
                            ("1", false) => 2..=51,
                            _ => 52..=60,
                        };
                        Json(json!({"posts": ids.map(post).collect::<Vec<_>>()}))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // 51 is still a favorite on the site; 99 was really unfavorited.
        db.call(|c| {
            for id in ["51", "99"] {
                c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, id, format!("{id}.png")])?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let mut progress = progress(&site);
        let t = Transport {
            allow_loopback: true,
        };
        let mode = Mode::Full {
            delete_missing: true,
        };
        let result = sync_site(&db, &t, &site, mode, &mut progress).await;
        server.abort();
        assert!(result.is_ok(), "{result:?}");
        let kept = db
            .call(|c| {
                let mut s = c.prepare("SELECT remote_id FROM favorite_items ORDER BY remote_id")?;
                let rows = s.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap();
        assert_eq!(kept, ["51"]);
    }
    #[tokio::test]
    async fn a_failed_tap_on_an_owed_favorite_keeps_it_owed() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        db.call(|c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','http://127.0.0.1:1','fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID])?;
            set_pending(c, "fixture", "7", true)
        })
        .await
        .unwrap();
        let (status, _) = request(
            &db,
            "POST",
            "/explore/favorite",
            json!({"siteId": "fixture", "remoteId": "7"}),
        )
        .await;
        assert_ne!(status, 200);
        assert!(is_pending(&db, "fixture", "7").await.unwrap());
    }
    /// A registered site with favorite 7. The channel says when its file is asked for, and each
    /// permit of the semaphore lets one request have it.
    async fn held_download(
        db: &Database,
    ) -> (
        Site,
        tokio::sync::mpsc::Receiver<()>,
        std::sync::Arc<tokio::sync::Semaphore>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let post = json!({"id":7,"file":{"url":format!("{base}/file.png"),"ext":"png"},"tags":{"general":["x"]},"pools":[],"relationships":{}});
        let (asked, asks) = tokio::sync::mpsc::channel(1);
        let send = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
        let gate = send.clone();
        let mut picture = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(64, 64)
            .write_to(&mut picture, image::ImageFormat::Png)
            .unwrap();
        let picture = picture.into_inner();
        let single = post.clone();
        let app = axum::Router::new()
            .route("/favorites.json", post_route())
            .route(
                "/posts/{id}",
                get(move || async move { Json(json!({ "post": single })) }),
            )
            .route(
                "/posts.json",
                get(move || async move { Json(json!({ "posts": [post] })) }),
            )
            .route(
                "/file.png",
                get(move || async move {
                    asked.send(()).await.unwrap();
                    gate.acquire().await.unwrap().forget();
                    picture
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let seeded = base.clone();
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            Ok(())
        })
        .await
        .unwrap();
        let site = Site {
            id: "fixture".into(),
            name: "Fixture".into(),
            engine: "e621".into(),
            base,
            username: Some("fake-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        (site, asks, send)
    }
    fn post_route() -> axum::routing::MethodRouter {
        post(|| async { Json(json!({})) })
    }
    /// Files in the library and favorites, as `files,favorites`.
    async fn saved_counts(db: &Database) -> String {
        db.call(|c| {
            Ok(c.query_row(
                "SELECT (SELECT count(*) FROM files) || ',' || (SELECT count(*) FROM favorite_items)",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn a_favorite_removed_while_its_file_downloads_stays_removed() {
        if !allows_local_sites(
            "favorites::tests::a_favorite_removed_while_its_file_downloads_stays_removed",
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let (site, mut asks, send) = held_download(&db).await;
        let t = Transport {
            allow_loopback: true,
        };
        for (from_sync, other_device) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            db.favorites.changes.lock().unwrap().clear();
            db.call(|c| {
                c.execute("DELETE FROM favorite_choices", [])?;
                set_pending(c, "fixture", "7", true)
            })
            .await
            .unwrap();
            let (worker, site, t) = (db.clone(), site.clone(), t.clone());
            let import = tokio::spawn(async move {
                if from_sync {
                    let mode = Mode::Full {
                        delete_missing: false,
                    };
                    sync_site(&worker, &t, &site, mode, &mut progress(&site)).await
                } else {
                    resume_one(&worker, &t, &site.id, "7").await
                }
            });
            asks.recv().await.unwrap();
            {
                let _writes =
                    tokio::time::timeout(Duration::from_secs(5), db.favorites.writes.lock())
                        .await
                        .expect("a download kept the other favorite changes waiting");
                if other_device {
                    let later = SystemTime::now() + Duration::from_secs(1);
                    db.call(move |c| {
                        take_choice(c, "fixture", "7", "removed", &library::iso_millis(later))
                    })
                    .await
                    .unwrap();
                } else {
                    db.call(|c| set_pending(c, "fixture", "7", false))
                        .await
                        .unwrap();
                    db.favorites
                        .changes
                        .lock()
                        .unwrap()
                        .insert(("fixture".into(), "7".into()), true);
                }
            }
            send.add_permits(1);
            import.await.unwrap().unwrap();
            assert_eq!(
                saved_counts(&db).await,
                "0,0",
                "from sync: {from_sync}, on another device: {other_device}"
            );
        }
    }
    #[tokio::test]
    async fn a_favorite_saved_by_two_requests_at_once_is_saved_once() {
        if !allows_local_sites(
            "favorites::tests::a_favorite_saved_by_two_requests_at_once_is_saved_once",
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let (site, mut asks, send) = held_download(&db).await;
        let t = Transport {
            allow_loopback: true,
        };
        db.call(|c| set_pending(c, "fixture", "7", true))
            .await
            .unwrap();
        let resume = || {
            let (db, t, site) = (db.clone(), t.clone(), site.id.clone());
            tokio::spawn(async move { resume_one(&db, &t, &site, "7").await })
        };
        let (first, second) = (resume(), resume());
        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(5), asks.recv())
                .await
                .expect("one download waited for the other")
                .unwrap();
        }
        send.add_permits(2);
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        assert_eq!(saved_counts(&db).await, "1,1");
    }
    #[tokio::test]
    async fn an_owed_favorite_removed_before_its_turn_is_not_sent_to_the_site() {
        if !allows_local_sites(
            "favorites::tests::an_owed_favorite_removed_before_its_turn_is_not_sent_to_the_site",
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let (_, mut asks, send) = held_download(&db).await;
        send.add_permits(1);
        let t = Transport {
            allow_loopback: true,
        };
        db.call(|c| decline(c, "fixture", "7", true)).await.unwrap();
        resume_one(&db, &t, "fixture", "7").await.unwrap();
        let removed = db
            .call(|c| declined(c, "fixture", &["7".to_owned()]))
            .await
            .unwrap();
        assert!(!removed.is_empty(), "it was made a favorite again");
        assert!(asks.try_recv().is_err());
        assert_eq!(saved_counts(&db).await, "0,0");
    }
    #[tokio::test]
    async fn an_owed_favorite_that_can_never_be_saved_is_dropped_and_other_failures_stay_owed() {
        use axum::{http::StatusCode, response::IntoResponse, routing::any, Router};
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        // Post 9 was deleted; the site accepts post 8, whose file it no longer has, and refuses
        // post 7 for another reason.
        let app = Router::new().fallback(any(|request: Request<Body>| async move {
            let path = request.uri().path().to_owned();
            let body = to_bytes(request.into_body(), 1000).await.unwrap();
            match path.as_str() {
                "/favorites.json" if body.ends_with(b"post_id=8") => Json(json!({})).into_response(),
                "/favorites.json" => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
                "/posts/9.json" => Json(json!({"id": 9, "flags": {"deleted": true}})).into_response(),
                "/posts/7.json" => Json(json!({"id": 7, "flags": {"deleted": false}, "file": {"url": null}, "tags": {}, "pools": [], "relationships": {}})).into_response(),
                "/posts.json" => Json(json!({"posts": []})).into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, base])?;
            set_pending(c, "fixture", "9", true)?;
            set_pending(c, "fixture", "8", true)?;
            set_pending(c, "fixture", "7", true)
        })
        .await
        .unwrap();
        resume_pending(
            &db,
            &Transport {
                allow_loopback: true,
            },
        )
        .await;
        server.abort();
        let owed = db
            .call(|c| {
                let mut statement =
                    c.prepare("SELECT remote_id FROM pending_favorites ORDER BY remote_id")?;
                let ids = statement
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(ids)
            })
            .await
            .unwrap();
        assert_eq!(owed, ["7"]);
    }
}
