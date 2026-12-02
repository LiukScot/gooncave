//! Saving searches and following or unfollowing artists.

use super::*;

pub(super) async fn save_tags(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    let tags = store::normalize_searches(&body(p)?["tags"])?;
    update_tags(&db, tags, false).await
}
/// Adds one tag (`tag`, written the way a booru names it) or one whole search (`search`, whose
/// spaces and operators such as `~`, `-` and `score:>5` are kept). A single name that is an artist
/// is followed as an artist instead (see `follows_as_artist`); `artist: true` says the caller
/// already knows it is one.
pub(super) async fn add_tag(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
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
pub(super) async fn follows_as_artist(db: &Database, entry: &str, hinted: bool) -> Result<bool> {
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
pub(super) async fn update_tags(
    db: &Database,
    mut tags: Vec<String>,
    append: bool,
) -> Result<Json<Value>> {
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
pub(super) async fn follow(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    set_artist(&db, body(p)?, true).await
}
pub(super) async fn unfollow(State(db): State<Database>, p: Payload) -> Result<Json<Value>> {
    set_artist(&db, body(p)?, false).await
}
/// Adds or removes one artist in GoonCave's list and answers at once; the sync that passes the
/// change on to FurAffinity runs afterwards (see [`sync_watchlists_soon`]).
pub(super) async fn set_artist(db: &Database, v: Value, desired: bool) -> Result<Json<Value>> {
    let sites = boorus::sites(db).await?;
    change_artist(db, Transport::default(), sites, v, desired).await
}
pub(super) async fn change_artist(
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
pub(super) fn sync_watchlists_soon(db: &Database, t: Transport, sites: Vec<Site>) {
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
