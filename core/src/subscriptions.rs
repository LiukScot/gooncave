use crate::{
    booru_engines::{self, Search},
    booru_http::{Transport, USER_NOT_FOUND},
    boorus::{self, Site},
    db::{write_setting, Database},
    explore, subscription_remote as remote, subscription_store as store, Error, Result,
};
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

mod reads;
pub(crate) use reads::*;

pub(crate) const PAGE_SIZE: usize = 40;
const MAX_PAGE: usize = 1000;
type Payload = std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>;

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/settings/subscriptions", get(settings))
        .route(
            "/settings/subscriptions/tags",
            get(tags).put(save_tags).post(add_tag),
        )
        .route(
            "/settings/subscriptions/artists",
            post(follow).delete(unfollow),
        )
        .route(
            "/settings/subscriptions/pools",
            get(pools).post(follow_pool).delete(unfollow_pool),
        )
}
fn body(p: Payload) -> Result<Value> {
    let Json(v) = p.map_err(|_| Error::Invalid("Send a valid JSON object.".into()))?;
    if !v.is_object() {
        return Err(Error::Invalid("Send a JSON object.".into()));
    }
    Ok(v)
}
fn text(v: &Value, key: &str, max: usize) -> Result<String> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= max)
        .map(|s| s.trim().to_owned())
        .ok_or_else(|| Error::Invalid(format!("Supply {key} with 1 through {max} characters.")))
}
/// The saved searches and artists as stored, without the FurAffinity sync `settings` runs.
async fn tags(State(db): State<Database>) -> Result<Json<Value>> {
    let (tags, artists, aliases) = db
        .call(|c| {
            let tags = store::searches(c)?;
            let aliases = aliases(c, &tags)?;
            Ok((tags, store::artists(c)?, aliases))
        })
        .await?;
    Ok(Json(
        json!({"tags":tags,"artists":artists,"aliases":aliases}),
    ))
}
/// The saved single-tag searches the tag vocabulary has renamed, with the tag they now go by: a
/// site answers the old name with posts carrying only the new one.
pub(crate) fn aliases(
    c: &rusqlite::Connection,
    tags: &[String],
) -> Result<HashMap<String, String>> {
    let mut renamed = HashMap::new();
    for tag in tags {
        if tag.contains([' ', ':', '*']) || tag.starts_with(['-', '~']) {
            continue;
        }
        let now = crate::tags::canonical(c, &crate::tags::normalize(tag))?;
        if now != crate::tags::normalize(tag) {
            renamed.insert(tag.clone(), now);
        }
    }
    Ok(renamed)
}
async fn settings(State(db): State<Database>) -> Result<Json<Value>> {
    // A running sync (the feed's first page, or a follow) covers the watchlists; the page must
    // not wait for it.
    let guard = db.subscriptions.try_lock().ok();
    overview(&db, guard.is_some()).await
}
/// Whether a feed post carrying `post_tags` (normalized) matches the saved search `entry`.
/// Meta terms (`score:>5`) and exclusions (`-x`) are ignored; an entry with no positive term
/// matches nothing (shortcut: the real query semantics live on each site).
fn matches_search(entry: &str, post_tags: &HashSet<String>) -> bool {
    let (mut all, mut any, mut optional, mut positive) = (true, false, false, false);
    for term in entry.split_whitespace() {
        if term.starts_with('-') || term.contains(':') {
            continue;
        }
        positive = true;
        match term.strip_prefix('~') {
            Some(tag) => {
                optional = true;
                any |= post_tags.contains(&crate::tags::normalize(tag));
            }
            None => all &= post_tags.contains(&crate::tags::normalize(term)),
        }
    }
    positive && all && (any || !optional)
}
/// The ids of the enabled sites where each saved search and artist has had results in the feed
/// (see [`record_site_hits`]), read without any request. FurAffinity sites count an artist from
/// the watchlist snapshot.
fn site_hits(
    c: &rusqlite::Connection,
    sites: &[Site],
    entries: &[&String],
) -> Result<HashMap<String, Vec<String>>> {
    let seen = store::site_hits(c)?;
    let mut hits: HashMap<String, Vec<String>> = HashMap::new();
    for site in sites.iter().filter(|s| s.enabled) {
        let fa = (site.engine == "furaffinity")
            .then(|| store::seen_artists(c, &site.id))
            .transpose()?
            .map(Option::unwrap_or_default);
        for entry in entries {
            let found = match &fa {
                Some(watched) => watched.contains(*entry),
                None => seen.get(*entry).is_some_and(|ids| ids.contains(&site.id)),
            };
            if found {
                hits.entry((*entry).clone())
                    .or_default()
                    .push(site.id.clone());
            }
        }
    }
    Ok(hits)
}
/// The saved searches that name one artist: a single plain tag that the tag vocabulary and the
/// library call an artist, or do not know at all. Booru artists are most single-tag searches, and
/// a tag the vocabulary files as a species, character or anything else (`cat`) stays a search.
/// They stay searches in storage: only FurAffinity users go in the artist list, which is synced
/// with each FurAffinity watchlist.
fn artist_searches(c: &rusqlite::Connection, tags: &[String]) -> Result<Vec<String>> {
    let mut s = c.prepare(
        "SELECT EXISTS(SELECT 1 FROM tag_categories WHERE tag=?1 AND category='artist')
            OR EXISTS(SELECT 1 FROM file_tags WHERE canonical_tag=?1 AND category='artist')
            OR NOT (EXISTS(SELECT 1 FROM tag_categories WHERE tag=?1)
                OR EXISTS(SELECT 1 FROM file_tags WHERE canonical_tag=?1))",
    )?;
    let mut artists = Vec::new();
    for tag in tags {
        if tag.contains([' ', ':', '*']) || tag.starts_with(['-', '~']) {
            continue;
        }
        if s.query_row([tag], |r| r.get(0))? {
            artists.push(tag.clone());
        }
    }
    Ok(artists)
}
/// The saved searches and artists, with `siteHits`: the enabled sites where each has results, and
/// `artistSearches` (see [`artist_searches`]).
/// With `sync`, each FurAffinity account's watchlist is first merged into the artists; the
/// caller holds the `subscriptions` lock.
async fn overview(db: &Database, sync: bool) -> Result<Json<Value>> {
    let sites = boorus::sites(db).await?;
    let errors = if sync {
        sync_artists(db, &Transport::default(), &sites).await?
    } else {
        vec![]
    };
    let (tags, artists, hits, artist_searches) = db
        .call(move |c| {
            let (tags, artists) = (store::searches(c)?, store::artists(c)?);
            let entries: Vec<&String> = tags.iter().chain(&artists).collect();
            let hits = site_hits(c, &sites, &entries)?;
            let artist_searches = artist_searches(c, &tags)?;
            Ok((tags, artists, hits, artist_searches))
        })
        .await?;
    let targets: Vec<Value> = tags
        .iter()
        .map(|tag| json!({"kind":"tag","value":tag}))
        .chain(
            artists
                .iter()
                .map(|artist| json!({"kind":"artist","value":artist})),
        )
        .collect();
    Ok(Json(
        json!({"tags":tags,"artists":artists,"artistSearches":artist_searches,"siteHits":hits,"artistErrors":errors,"targets":targets}),
    ))
}
/// Follow changes refused in a row before one account's sync stops for this round.
const MAX_FOLLOW_FAILURES: usize = 3;
/// Settings unfollows one artist and syncs at once, so more than this many removals in one sync
/// means the local list was lost or emptied (a restored backup, a sync gone wrong), not chosen.
const MAX_UNWATCH_AT_ONCE: usize = 3;
/// Two-way sync of the artists with each enabled FurAffinity watchlist (see `store::reconcile`).
/// A failed account is returned as an error and retried on the next sync; its changes are kept.
/// The caller holds the `subscriptions` lock.
pub(crate) async fn sync_artists(
    db: &Database,
    t: &Transport,
    sites: &[Site],
) -> Result<Vec<Value>> {
    let mut errors = Vec::new();
    for site in sites
        .iter()
        .filter(|s| s.enabled && s.engine == "furaffinity")
    {
        let failed =
            |e: &Error| json!({"siteId":site.id,"siteName":site.name,"error":e.to_string()});
        let watched = match remote::artists(t, site).await {
            Ok(names) => names.iter().map(|n| n.to_lowercase()).collect::<Vec<_>>(),
            Err(e) => {
                errors.push(failed(&e));
                continue;
            }
        };
        let id = site.id.clone();
        let (seen, local) = db
            .call(move |c| Ok((store::seen_artists(c, &id)?, store::artists(c)?)))
            .await?;
        let mut plan = store::reconcile(&watched, seen.as_deref(), &local);
        if plan.unwatch.len() > MAX_UNWATCH_AT_ONCE {
            eprintln!(
                "[developer] The artist list lost {} FurAffinity artists at once; they are imported again instead of unwatched",
                plan.unwatch.len()
            );
            errors.push(failed(&Error::Invalid(format!(
                "{} artists left the list at once, so they were added back instead of unwatched on FurAffinity. Unfollow them one at a time.",
                plan.unwatch.len()
            ))));
            // Only the lost artists come back: the rest of the plan stays, so an artist unwatched
            // on FurAffinity since the last sync is not watched again.
            plan.local.append(&mut plan.unwatch);
        }
        if plan.local.len() > store::MAX_ARTISTS {
            // Saving it would leave a list GoonCave refuses to read back.
            errors.push(failed(&Error::Invalid(format!(
                "Importing this watchlist would pass {} followed artists. Unfollow some, then reload.",
                store::MAX_ARTISTS
            ))));
            continue;
        }
        let mut now = watched;
        // `seen` with only this sync's own watches and unwatches, for a list changed meanwhile.
        let mut done = seen.unwrap_or_default();
        let mut missing = Vec::new();
        let mut failures_in_a_row = 0;
        for (artist, watch) in plan
            .watch
            .iter()
            .map(|a| (a, true))
            .chain(plan.unwatch.iter().map(|a| (a, false)))
        {
            if let Err(e) = remote::set_artist(t, site, artist, watch).await {
                // Not on FurAffinity: the name stays a search on the boorus and is no failure.
                if matches!(e, Error::Refused { code, .. } if code == USER_NOT_FOUND) {
                    if watch {
                        missing.push(artist.clone());
                    }
                    continue;
                }
                // One artist FurAffinity does not know must not hold back the others; a run of
                // refusals is an expired session, where every further request would fail too.
                errors.push(failed(&Error::Invalid(format!("{artist}: {e}"))));
                failures_in_a_row += 1;
                if failures_in_a_row == MAX_FOLLOW_FAILURES {
                    break;
                }
                continue;
            }
            failures_in_a_row = 0;
            if watch {
                now.push(artist.clone());
                done.push(artist.clone());
            } else {
                now.retain(|a| a != artist);
                done.retain(|a| a != artist);
            }
        }
        let id = site.id.clone();
        db.call(move |c| {
            let tx = c.transaction()?;
            // A follow or device sync may have changed the list during the requests above.
            // Saving would drop that change, and saving the whole watchlist would read its new
            // artists as removed here next time; the next sync starts from the new list. It still
            // needs what this sync changed on FurAffinity, or it reads that as changed there.
            if store::artists(&tx)? != local {
                store::save_seen_artists(&tx, &id, &done)?;
            } else {
                plan.local.retain(|a| !missing.contains(a));
                if plan.local != local {
                    store::save_artists(&tx, &plan.local)?;
                    if !missing.is_empty() {
                        eprintln!(
                            "[developer] {} followed artists are not on FurAffinity and are now searches",
                            missing.len()
                        );
                        let searches = store::searches(&tx)?;
                        let searches = searches.iter().chain(&missing).collect::<Vec<_>>();
                        write_setting(
                            &tx,
                            "subscriptions.tags",
                            &json!(store::normalize_searches(&json!(searches))?),
                        )?;
                    }
                }
                store::save_seen_artists(&tx, &id, &now)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    }
    Ok(errors)
}
async fn save_tags(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    let tags = store::normalize_searches(&body(p)?["tags"])?;
    update_tags(&db, tags, false).await
}
/// Adds one tag (`tag`, written the way a booru names it) or one whole search (`search`, whose
/// spaces and operators such as `~`, `-` and `score:>5` are kept). A single name that is an artist
/// is followed as an artist instead (see `follows_as_artist`); `artist: true` says the caller
/// already knows it is one.
async fn add_tag(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    let body = body(p)?;
    let entry = if body.get("search").is_some() {
        text(&body, "search", 100)?
    } else {
        crate::tags::normalize(&text(&body, "tag", 100)?)
    };
    let tags = store::normalize_searches(&json!([entry]))?;
    if follows_as_artist(&db, &tags[0], body["artist"] == true).await? {
        return set_artist(&db, json!({"artist":tags[0]}), true).await;
    }
    update_tags(&db, tags, true).await
}
/// Whether `entry` is one plain name (no spaces, `~`, `-` or `:` operators) that FurAffinity can
/// follow and that `hinted` or the tag vocabulary or the library's own tags call an artist.
async fn follows_as_artist(db: &Database, entry: &str, hinted: bool) -> Result<bool> {
    if entry.contains([' ', ':']) || entry.starts_with(['-', '~']) || remote::artist(entry).is_err()
    {
        return Ok(false);
    }
    if hinted {
        return Ok(true);
    }
    let tag = entry.to_owned();
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_categories WHERE tag=?1 AND category='artist')
                OR EXISTS(SELECT 1 FROM file_tags WHERE canonical_tag=?1 AND category='artist')",
            [&tag],
            |r| r.get(0),
        )?)
    })
    .await
}
async fn update_tags(db: &Database, mut tags: Vec<String>, append: bool) -> Result<Json<Value>> {
    db.call(move |c| {
        let tx = c.transaction()?;
        let previous = store::searches(&tx)?;
        if append {
            tags = store::normalize_searches(&json!(previous
                .iter()
                .chain(tags.iter())
                .cloned()
                .collect::<Vec<_>>()))?;
        }
        if previous != tags {
            write_setting(&tx, "subscriptions.tags", &json!(tags))?;
        }
        let artists = store::artists(&tx)?;
        tx.commit()?;
        Ok(Json(json!({"tags":tags,"artists":artists})))
    })
    .await
}
async fn follow(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    set_artist(&db, body(p)?, true).await
}
async fn unfollow(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    set_artist(&db, body(p)?, false).await
}
/// Adds or removes one artist in GoonCave's list and answers at once; the sync that passes the
/// change on to FurAffinity runs afterwards (see [`sync_watchlists_soon`]).
async fn set_artist(db: &Database, v: Value, desired: bool) -> Result<Json<Value>> {
    let sites = boorus::sites(db).await?;
    change_artist(db, Transport::default(), sites, v, desired).await
}
async fn change_artist(
    db: &Database,
    t: Transport,
    sites: Vec<Site>,
    v: Value,
    desired: bool,
) -> Result<Json<Value>> {
    let artist = remote::artist(&text(&v, "artist", 50)?)?.to_lowercase();
    // Not under the `subscriptions` lock, which a running sync holds while it reads a whole
    // watchlist: that sync saves nothing once the list has changed under it, so this change stays.
    db.call(move |c| {
        let tx = c.transaction()?;
        let mut artists = store::artists(&tx)?;
        let before = artists.len();
        if desired {
            if !artists.contains(&artist) {
                if before >= store::MAX_ARTISTS {
                    return Err(Error::Invalid(format!(
                        "Follow at most {} artists.",
                        store::MAX_ARTISTS
                    )));
                }
                artists.push(artist);
            }
        } else {
            artists.retain(|a| *a != artist);
        }
        if artists.len() != before {
            store::save_artists(&tx, &artists)?;
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    sync_watchlists_soon(db, t, sites);
    overview(db, false).await
}
/// Syncs the FurAffinity watchlists in the background, after any sync already running. Several
/// changes made while one waits share it: it reads the list when it starts.
fn sync_watchlists_soon(db: &Database, t: Transport, sites: Vec<Site>) {
    use std::sync::atomic::Ordering;
    if db.watchlist_sync_queued.swap(true, Ordering::SeqCst) {
        return;
    }
    let db = db.clone();
    tokio::spawn(async move {
        let _guard = db.subscriptions.lock().await;
        db.watchlist_sync_queued.store(false, Ordering::SeqCst);
        match sync_artists(&db, &t, &sites).await {
            Ok(errors) => {
                for error in errors {
                    eprintln!("[developer] FurAffinity watchlist sync failed after a follow change: {error}");
                }
            }
            Err(error) => eprintln!(
                "[developer] FurAffinity watchlist sync failed after a follow change: {error}"
            ),
        }
    });
}
/// Followed pools of sites that still exist; a deleted site takes its pools out of view.
async fn pools(State(db): State<Database>) -> Result<Json<Value>> {
    let sites = boorus::sites(&db)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect::<HashSet<_>>();
    let pools = db.call(|c| store::pools(c)).await?;
    let pools = pools
        .into_iter()
        .filter(|p| sites.contains(&p.site_id))
        .collect::<Vec<_>>();
    Ok(Json(json!({"pools":pools})))
}
fn pool_target(v: &Value) -> Result<(String, String)> {
    let site = text(v, "siteId", 100)?;
    let pool = booru_engines::id(&v["poolId"])
        .map_err(|_| Error::Invalid("Supply a valid poolId.".into()))?;
    Ok((site, pool))
}
async fn follow_pool(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    let (site_id, pool_id) = pool_target(&body(p)?)?;
    let site = boorus::site(&db, site_id.clone())
        .await?
        .ok_or_else(|| Error::Invalid("This site no longer exists. Reload Accounts.".into()))?;
    if !matches!(site.engine.as_str(), "e621" | "danbooru") {
        return Err(Error::Invalid("This site has no pools.".into()));
    }
    // Name and cover come from the booru, never from the caller.
    let (pool_id, name, post_count, cover_url) =
        explore::pool_summary(&Transport::default(), &site, &pool_id).await?;
    let followed = store::PoolSubscription {
        site_id,
        site_name: site.name,
        pool_id,
        name,
        post_count,
        cover_url,
    };
    db.call(move |c| {
        let tx = c.transaction()?;
        let mut pools = store::pools(&tx)?;
        if !pools
            .iter()
            .any(|p| p.site_id == followed.site_id && p.pool_id == followed.pool_id)
        {
            if pools.len() >= store::MAX_POOLS {
                return Err(Error::Invalid(format!(
                    "Follow at most {} pools.",
                    store::MAX_POOLS
                )));
            }
            pools.push(followed);
            store::save_pools(&tx, &pools)?;
        }
        tx.commit()?;
        Ok(Json(json!({"pools":pools})))
    })
    .await
}
async fn unfollow_pool(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    let (site_id, pool_id) = pool_target(&body(p)?)?;
    db.call(move |c| {
        let tx = c.transaction()?;
        let mut pools = store::pools(&tx)?;
        let before = pools.len();
        pools.retain(|p| !(p.site_id == site_id && p.pool_id == pool_id));
        if pools.len() != before {
            store::save_pools(&tx, &pools)?;
        }
        tx.commit()?;
        Ok(Json(json!({"pools":pools})))
    })
    .await
}
#[cfg(test)]
mod tests;
