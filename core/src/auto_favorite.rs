use crate::{
    booru_favorites as remote,
    booru_http::Transport,
    boorus::{self, Site},
    db::{Database, OWNER_ID},
    library::NOW,
    source_matches::Match,
    source_store::{self, File},
    Error, Result,
};
use rusqlite::params;

/// Favorites `file`'s best trusted source match on its site when that site has
/// "Auto-favorite source matches" on. Returns the favorited `(provider, post id)`,
/// or `None` when nothing qualifies. The favorite row points at the library file,
/// so the next sync recognises the post instead of downloading it again.
pub(crate) async fn from_source(
    db: &Database,
    t: &Transport,
    file: &File,
) -> Result<Option<(String, String)>> {
    favorite_best(db, t, file, &boorus::sites(db).await?).await
}

async fn favorite_best(
    db: &Database,
    t: &Transport,
    file: &File,
    sites: &[Site],
) -> Result<Option<(String, String)>> {
    let id = file.id.clone();
    let (runs, known) = db
        .call(move |c| {
            Ok((
                source_store::runs(c, &id)?,
                source_store::known_sources(c, &id)?,
            ))
        })
        .await?;
    let mut best: Option<(f64, &Site, String, String)> = None;
    for run in runs.iter().filter(|r| r["status"] == "COMPLETED") {
        let provider = run["provider"]
            .as_str()
            .ok_or_else(|| Error::Storage("Invalid saved source provider.".into()))?;
        let results = run["results"].as_array().filter(|r| !r.is_empty()).cloned();
        let candidates = results.unwrap_or_else(|| vec![run.clone()]);
        for candidate in candidates {
            let (Some(url), Some(score)) =
                (candidate["sourceUrl"].as_str(), candidate["score"].as_f64())
            else {
                continue;
            };
            let trusted = Match {
                url: url.into(),
                score,
                name: None,
                thumbnail: None,
                distance: candidate["distance"].as_f64(),
            }
            .trusted(provider)
                // A Fluffle match counts once its tags were copied, which needs the same picture.
                && (provider != "FLUFFLE" || known.iter().any(|(_, known)| known == url));
            if !trusted || best.as_ref().is_some_and(|(top, ..)| score <= *top) {
                continue;
            }
            if let Some((site, post)) = sites
                .iter()
                .find_map(|s| source_store::candidate(s, url).map(|post| (s, post)))
            {
                best = Some((score, site, post, url.to_owned()));
            }
        }
    }
    let Some((_, site, post, url)) = best else {
        return Ok(None);
    };
    if site.public["siteAutoFavEnabled"] != true || remote::require(site, true).is_err() {
        return Ok(None);
    }
    // Held from the check on, so a removal, here or from another device, cannot come between.
    let _guard = db.favorites.writes.lock().await;
    let provider = remote::provider(site);
    let (key, remote_id, site_id) = (provider.clone(), post.clone(), site.id.clone());
    // A post already recorded as a favorite keeps its record, so a downloaded copy is not orphaned.
    // A post the person unfavorited stays unfavorited.
    let marked = db
        .call(move |c| {
            let saved = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM favorite_items WHERE user_id=?1 AND provider=?2 AND remote_id=?3)",
                params![OWNER_ID, key, remote_id],
                |r| r.get::<_, bool>(0),
            )?;
            Ok(saved || !crate::favorites::declined(c, &site_id, std::slice::from_ref(&remote_id))?.is_empty())
        })
        .await?;
    if marked {
        return Ok(None);
    }
    crate::boorus::access::favorite(db, t, site, &post, true).await?;
    crate::subscription_feed::set_favorited(db, &site.id, &post, true).await?;
    let (path, key, remote_id) = (file.path.clone(), provider.clone(), post.clone());
    db.call(move |c| {
        c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,source_url,file_url,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,NULL,{NOW},{NOW}) ON CONFLICT(user_id,provider,remote_id) DO UPDATE SET file_path=excluded.file_path,source_url=excluded.source_url,file_url=NULL,updated_at=excluded.updated_at"),params![OWNER_ID,key,remote_id,path,url])?;
        Ok(())
    })
    .await?;
    db.favorites.mark_removed(provider.clone(), &post, false)?;
    Ok(Some((provider, post)))
}

#[cfg(test)]
mod tests;
