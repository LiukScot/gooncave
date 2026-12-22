//! When and how the favorites of each site are synced with the library.

use super::*;
use crate::library::NOW;

/// When the automatic syncs are next due, on the wall clock so a device that slept catches up on wake.
pub(super) struct Schedule {
    pub(super) full: SystemTime,
    pub(super) short: SystemTime,
}
impl Schedule {
    pub(super) fn new(now: SystemTime) -> Self {
        Self {
            full: now + FIRST_FULL_SYNC,
            short: now + SHORT_SYNC_INTERVAL,
        }
    }
    /// The sync due at `now`, if any, and when the next ones are due after it.
    pub(super) fn take(&mut self, now: SystemTime) -> Option<Mode> {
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
pub(super) async fn schedule(db: Database) {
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
/// Whether the favorites of `site` get a full sync every day, which reads every saved post.
pub(crate) fn synced_daily(site: &Site) -> bool {
    site.public["siteAutoSyncMidnight"] == true && remote::require(site, false).is_ok()
}
/// Starts `mode` for the sites with automatic sync on; a sync already running makes it skip this turn.
pub(crate) async fn sync_automatic(db: &Database, mode: Mode) -> Result<()> {
    let sites = boorus::sites(db)
        .await?
        .into_iter()
        .filter(|s| s.enabled && synced_daily(s))
        .collect::<Vec<_>>();
    if !sites.is_empty() {
        begin(db, sites, mode)?;
    }
    Ok(())
}
pub(super) async fn queue(db: Database) {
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
pub(super) fn progress(site: &Site) -> Value {
    json!({"provider":remote::provider(site),"siteName":site.name,"stage":"fetching","fetched":0,"total":0,"processed":0,"added":0,"removed":0,"skipped":0,"errors":[]})
}
pub(super) async fn sync(db: &Database, t: &Transport, sites: Vec<Site>, mode: Mode) -> Result<()> {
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
pub(super) async fn all_saved(db: &Database, site: &Site, posts: &[Value]) -> Result<bool> {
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
/// Whether the listing says the site has no file for this post. The other engines list only ids,
/// so their posts always count as having one.
fn without_file(site: &Site, post: &Value) -> bool {
    matches!(site.engine.as_str(), "e621" | "danbooru" | "szurubooru") && post["fileUrl"].is_null()
}
/// The posts a site lists as favorites.
#[derive(Default)]
pub(super) struct Listed {
    ids: HashSet<String>,
    without_file: HashSet<String>,
}
impl Listed {
    /// Adds the post; `false` when it was already there.
    fn add(&mut self, site: &Site, post: &Value) -> Result<bool> {
        let id = engines::id(&post["remoteId"])?;
        if without_file(site, post) {
            self.without_file.insert(id.clone());
        }
        Ok(self.ids.insert(id))
    }
    /// Whether the site can give the file of this favorite.
    fn offers(&self, id: &str) -> bool {
        self.ids.contains(id) && !self.without_file.contains(id)
    }
}
/// Every post the site lists as a favorite now, read without importing anything.
pub(super) async fn listed_now(t: &Transport, site: &Site) -> Result<Listed> {
    let mut listed = Listed::default();
    let mut cursor = None;
    let mut cursors = HashSet::new();
    for n in 1..=remote::PAGE_LIMIT {
        let (posts, next) = remote::page(t, site, n, cursor).await?;
        let done = remote::last_page(site, &posts, next.as_ref());
        let before = listed.ids.len();
        let empty = posts.is_empty();
        for post in &posts {
            listed.add(site, post)?;
        }
        if done {
            return Ok(listed);
        }
        let repeated = next
            .as_ref()
            .is_some_and(|url| !cursors.insert(url.to_string()));
        if repeated || (!empty && listed.ids.len() == before) {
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
/// The saved favorites of `site`, by post id.
async fn saved_ids(db: &Database, site: &Site) -> Result<Vec<String>> {
    let provider = remote::provider(site);
    let mut saved = Vec::new();
    let mut after = String::new();
    loop {
        let (provider, cursor) = (provider.clone(), after.clone());
        let items=db.call(move|c|{let mut s=c.prepare("SELECT remote_id FROM favorite_items WHERE user_id=?1 AND provider=?2 AND remote_id>?3 ORDER BY remote_id LIMIT 100")?;let rows=s.query_map(params![OWNER_ID,provider,cursor],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(rows)}).await?;
        let Some(last) = items.last() else {
            return Ok(saved);
        };
        after = last.clone();
        saved.extend(items);
    }
}
/// Notes which saved favorites the site no longer offers, so that a device short of space keeps
/// their files. `seen` is the whole list this sync read.
async fn note_missing(db: &Database, t: &Transport, site: &Site, seen: &Listed) -> Result<()> {
    let provider = remote::provider(site);
    let mut missing = saved_ids(db, site).await?;
    missing.retain(|id| !seen.offers(id));
    let known: HashSet<String> = {
        let provider = provider.clone();
        db.call(move |c| {
            let mut s = c.prepare("SELECT remote_id FROM missing_favorites WHERE provider=?1")?;
            let rows = s.query_map([provider], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await?
    };
    // A favorite can slip between two pages while files download. The list is read again only for
    // favorites not known to be missing yet.
    if missing.iter().any(|id| !known.contains(id)) {
        let listed = listed_now(t, site).await?;
        missing.retain(|id| !listed.offers(id));
    }
    db.call(move |c| {
        let tx = c.transaction()?;
        tx.execute(
            "DELETE FROM missing_favorites WHERE provider=?1 AND remote_id NOT IN (SELECT value FROM json_each(?2))",
            params![provider, json!(missing).to_string()],
        )?;
        tx.execute(
            &format!("INSERT OR IGNORE INTO missing_favorites (provider,remote_id,noticed_at) SELECT ?1,value,{NOW} FROM json_each(?2)"),
            params![provider, json!(missing).to_string()],
        )?;
        tx.execute(
            &format!("INSERT INTO favorite_listings (provider,completed_at) VALUES (?1,{NOW}) ON CONFLICT(provider) DO UPDATE SET completed_at=excluded.completed_at"),
            [provider],
        )?;
        tx.commit()?;
        Ok(())
    })
    .await
}
/// Removes the favorites the site no longer lists, except those added since the sync `started`.
pub(super) async fn remove_missing(
    db: &Database,
    t: &Transport,
    site: &Site,
    seen: &Listed,
    started: &str,
    p: &mut Value,
) -> Result<()> {
    let mut missing = saved_ids(db, site).await?;
    missing.retain(|id| !seen.ids.contains(id));
    if missing.is_empty() {
        return Ok(());
    }
    // Pages are read by number while files download: a favorite removed meanwhile moves every
    // later post up one page, and one is never seen. Only what a second, quick listing also lacks
    // is gone.
    let listed = listed_now(t, site).await?;
    for id in missing.into_iter().filter(|id| !listed.ids.contains(id)) {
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
pub(super) async fn sync_site(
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
    let mut seen = Listed::default();
    // A post that is gone or is not media is listed, but asks for no retry and holds up nothing.
    let mut retry = false;
    for n in 1..=remote::PAGE_LIMIT {
        let listed = library::iso_millis(SystemTime::now());
        let read = remote::page(t, site, n, cursor).await;
        // A listing that works says nothing about adding favorites; one the site refuses does.
        if read.is_err() {
            crate::boorus::access::record(db, site, "favorites", &read).await;
        }
        let (posts, next) = read?;
        mark_refavorited(db, site, &posts, listed.clone()).await?;
        if mode == Mode::Short && all_saved(db, site, &posts).await? {
            return Ok(());
        }
        let done = remote::last_page(site, &posts, next.as_ref());
        if let Some(ref url) = next {
            if !cursors.insert(url.to_string()) {
                return Err(Error::Remote(
                    "The favorites page repeated. Sync stopped safely.".into(),
                ));
            }
        }
        let empty = posts.is_empty();
        let mut fresh = 0;
        let added_before = p["added"].as_u64();
        for post in posts {
            let id = engines::id(&post["remoteId"])?;
            if !seen.add(site, &post)? {
                continue;
            }
            fresh += 1;
            p["fetched"] = json!(seen.ids.len());
            p["total"] = json!(seen.ids.len());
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
                    // A post no sync can save (gone, no file, not media) is no fault of the
                    // sync: it goes to the log, and only what a retry can fix is shown.
                    Err(error) if crate::favorite_library::cannot_save(&error) => {
                        eprintln!(
                            "[developer] {}: favorite {id} is not saved: {error}",
                            site.name
                        );
                    }
                    Err(error) => {
                        retry = true;
                        let errors = p["errors"].as_array_mut().unwrap();
                        if errors.len() < 100 {
                            errors.push(json!(format!("Post {id}: {error}")));
                        }
                    }
                }
            }
            p["processed"] = json!(seen.ids.len());
            db.favorites.update(|s| {
                s["message"] = json!(format!("{}: importing favorites", site.name));
                s["progress"]["providers"] = json!([p]);
            })?;
        }
        // Favorites come newest first, so a page that added nothing ends a short sync even when
        // it holds a post that cannot be saved.
        let quiet = mode == Mode::Short && p["added"].as_u64() == added_before;
        if done || quiet {
            if done && mode != Mode::Short {
                // The files stay on the device until a later sync can tell.
                if let Err(error) = note_missing(db, t, site, &seen).await {
                    eprintln!(
                        "[developer] {}: cannot tell which favorites the site deleted: {error}",
                        site.name
                    );
                }
            }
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
        if !empty && fresh == 0 {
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
