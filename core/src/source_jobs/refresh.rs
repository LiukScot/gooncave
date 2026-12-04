//! Refreshing the sources of one file or of every saved file.

use super::*;

pub(crate) async fn refresh_file(db: &Database, id: &str) -> Result<Option<usize>> {
    let _guard = db.sources.writes.try_lock().map_err(|_| {
        Error::Remote(
            "Another source update is running. Wait for it to finish, then try again.".into(),
        )
    })?;
    refresh_saved(db, id).await
}

/// The saved search results that are trusted and point at one of `sites`, with their score and
/// whether their picture must be checked first.
pub(super) fn trusted_candidates(
    rows: &[Value],
    sites: &[boorus::Site],
) -> Result<Vec<(String, String, f64, bool)>> {
    let mut candidates = Vec::new();
    for row in rows.iter().filter(|r| r["status"] == "COMPLETED") {
        let provider = row["provider"]
            .as_str()
            .ok_or_else(|| Error::Storage("Invalid saved source provider.".into()))?;
        for value in row["results"]
            .as_array()
            .ok_or_else(|| Error::Storage("Invalid saved source results.".into()))?
        {
            let Some(url) = value["sourceUrl"].as_str() else {
                continue;
            };
            let score = value["score"].as_f64().unwrap_or(0.0);
            let matched = Match {
                url: url.into(),
                score,
                name: None,
                thumbnail: None,
                distance: value["distance"].as_f64(),
            };
            if !matched.trusted(provider) {
                continue;
            }
            if let Some(site) = sites
                .iter()
                .find(|s| source_store::candidate(s, url).is_some())
            {
                let source = site.public["presetKey"]
                    .as_str()
                    .unwrap_or(&site.id)
                    .to_owned();
                candidates.push((source, url.into(), score, provider == "FLUFFLE"));
            }
        }
    }
    Ok(candidates)
}

pub(crate) async fn refresh_saved(db: &Database, id: &str) -> Result<Option<usize>> {
    refresh_sources(db, id, false).await
}

/// [`refresh_saved`], or with `unchecked_only` just the matches whose picture was never checked.
pub(super) async fn refresh_sources(
    db: &Database,
    id: &str,
    unchecked_only: bool,
) -> Result<Option<usize>> {
    let mut cancellation = db.sources.cancel.subscribe();
    let generation = *cancellation.borrow();
    let id = id.to_owned();
    let (file, known, rows) = db
        .call(move |c| {
            Ok((
                source_store::any_file(c, &id)?,
                source_store::known_sources(c, &id)?,
                source_store::runs(c, &id)?,
            ))
        })
        .await?;
    let Some(file) = file else { return Ok(None) };
    let sites = boorus::sites(db).await?;
    let mut candidates = trusted_candidates(&rows, &sites)?;
    // A post the file already has tags from was checked when they were copied, and one SauceNAO
    // also matched needs no check.
    let confirmed = known
        .iter()
        .map(|(_, url)| url.clone())
        .chain(candidates.iter().filter(|c| !c.3).map(|c| c.1.clone()))
        .collect::<Vec<_>>();
    for candidate in &mut candidates {
        candidate.3 &= !confirmed.contains(&candidate.1);
    }
    if unchecked_only {
        candidates.retain(|c| c.3);
    } else {
        candidates.extend(known.into_iter().map(|(site, url)| (site, url, 0.0, false)));
    }
    // A match to check against the picture waits until the picture is on this device.
    let unchecked = candidates.iter().filter(|c| c.3).count();
    if !file.local {
        candidates.retain(|c| !c.3);
    }
    let sources = select_sources(candidates);
    if sources.is_empty() {
        if !file.local && unchecked > 0 {
            return Err(Error::Invalid(
                "Its image search found a post to compare with the picture, which is on another device. Download it with Keep on device, then update the tags.".into(),
            ));
        }
        return Ok(Some(0));
    }
    tokio::select! {
        result=refresh(db,&file,&sources)=>Ok(Some(result?)),
        _=cancellation.wait_for(|current|*current!=generation)=>Err(Error::Remote("Tag refresh was cancelled. Completed updates were kept.".into())),
    }
}
