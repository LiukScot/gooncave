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

mod artists;
mod follows;
mod pools;
pub(crate) use artists::*;
use {follows::*, pools::*};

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
/// Whether `search` is one plain tag, with no operator or wildcard.
fn plain_tag(search: &str) -> bool {
    !search.contains(|c: char| c.is_whitespace() || c == ':' || c == '*')
        && !search.starts_with(['-', '~'])
}
/// The saved single-tag searches the tag vocabulary has renamed, with the tag they now go by: a
/// site answers the old name with posts carrying only the new one.
pub(crate) fn aliases(
    c: &rusqlite::Connection,
    tags: &[String],
) -> Result<HashMap<String, String>> {
    let mut renamed = HashMap::new();
    for tag in tags {
        if !plain_tag(tag) {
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
        if !plain_tag(tag) {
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
#[cfg(test)]
mod tests;
