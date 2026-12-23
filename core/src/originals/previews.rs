//! Previews of synced files fetched from the sync folder or from the sites they were saved from.

use super::*;

/// Why a file missing here still has no preview, by SHA-256, for the gallery tile. `true` when
/// asking the site again can help.
pub(super) static PREVIEW_PROBLEMS: std::sync::LazyLock<Mutex<HashMap<String, (String, bool)>>> =
    std::sync::LazyLock::new(Mutex::default);
/// Previews asked of the sites per batch, so a site is not asked for hundreds at once.
pub(super) const SITE_PREVIEWS_PER_BATCH: usize = 20;

pub(crate) fn preview_problem(sha: &str) -> Option<String> {
    PREVIEW_PROBLEMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(sha)
        .map(|(message, _)| message.clone())
}

pub(super) fn note_preview_problem(sha: &str, message: String, retry: bool) {
    PREVIEW_PROBLEMS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(sha.to_owned(), (message, retry));
}

pub(super) async fn preview_thumbnail(
    t: &Transport,
    site: &boorus::Site,
    url: &str,
    directory: &Path,
    sha: &str,
) -> Result<PathBuf> {
    let image = crate::gallery_matches::download(t, site, url).await?;
    let probe = media::probe(image.path(), media::MediaKind::Image).await?;
    media::thumbnail(
        image.path(),
        media::MediaKind::Image,
        probe,
        directory,
        &sha[..12],
        true,
    )
    .await
}

/// Gives a booru favorite at `location` that has no preview here the post's preview from its
/// site. Favorites not tried yet go first, so ones that keep failing do not
/// hold back the rest; a deleted post or a site no longer in Accounts is not asked again until
/// a restart. A site that cannot answer is skipped for the rest of the batch. Returns `true` when
/// more never-tried favorites wait and no site refused, so the caller should ask again at once.
pub(super) async fn site_previews(
    db: &Database,
    t: &Transport,
    location: &'static str,
    sites: impl std::future::Future<Output = Result<Vec<boorus::Site>>>,
) -> Result<bool> {
    // One row per favorite without a preview: bounded by the library.
    let candidates: Vec<(String, String, String)> = db
        .background_read(move |c| {
            let mut s = c.prepare(
                "SELECT f.sha256, MIN(fav.provider), MIN(fav.remote_id) FROM files f
                 JOIN favorite_items fav ON fav.user_id = ?1 AND fav.file_path = f.path
                 WHERE f.location_type = ?2 AND f.thumb_path IS NULL
                 GROUP BY f.sha256",
            )?;
            let rows = s
                .query_map([OWNER_ID, location], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await?;
    let mut wanted: Vec<(bool, (String, String, String))> = {
        let problems = PREVIEW_PROBLEMS.lock().unwrap_or_else(|p| p.into_inner());
        candidates
            .into_iter()
            .filter_map(|row| match problems.get(&row.0) {
                None => Some((false, row)),
                Some((_, true)) => Some((true, row)),
                Some((_, false)) => None,
            })
            .collect()
    };
    if wanted.is_empty() {
        return Ok(false);
    }
    wanted.sort_by_key(|(tried, _)| *tried);
    let untried = wanted.iter().filter(|(tried, _)| !tried).count();
    let sites = sites.await?;
    let directory = db.library().thumbnails.clone();
    let mut down = HashSet::new();
    for (_, (sha, provider, remote_id)) in wanted.into_iter().take(SITE_PREVIEWS_PER_BATCH) {
        if down.contains(&provider) {
            continue;
        }
        let Some(site) = sites
            .iter()
            .find(|s| s.enabled && booru_favorites::provider(s) == provider)
        else {
            note_preview_problem(&sha, "The site of this favorite is turned off or no longer in Accounts, so there is no preview.".into(), false);
            continue;
        };
        let post = match crate::booru_engines::single(t, site, &remote_id).await {
            Ok(Some(post)) => post,
            Ok(None) => {
                note_preview_problem(
                    &sha,
                    format!(
                        "{} no longer has this post, so there is no preview.",
                        site.name
                    ),
                    false,
                );
                continue;
            }
            Err(error) => {
                eprintln!(
                    "[developer] No preview from {} for post {remote_id}: {error}",
                    site.name
                );
                note_preview_problem(
                    &sha,
                    format!(
                        "{} did not give the preview: {error} GoonCave asks again in a minute.",
                        site.name
                    ),
                    true,
                );
                down.insert(provider);
                continue;
            }
        };
        // A video post's sample is the video itself on some engines; the preview is a picture.
        let mut made = Err(Error::Remote("The post has no preview picture.".into()));
        for url in ["sampleUrl", "previewUrl"]
            .iter()
            .filter_map(|key| post[*key].as_str())
        {
            made = preview_thumbnail(t, site, url, &directory, &sha).await;
            if made.is_ok() {
                break;
            }
        }
        match made {
            Ok(thumb) => {
                PREVIEW_PROBLEMS
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&sha);
                let stored = thumb.to_string_lossy().into_owned();
                db.call(move |c| {
                    c.execute(
                        // The original may have left this device or come back meanwhile.
                        &format!("UPDATE files SET thumb_path = ?1, updated_at = {NOW} WHERE sha256 = ?2 AND thumb_path IS NULL"),
                        params![stored, sha],
                    )?;
                    Ok(())
                })
                .await?;
            }
            Err(error) => {
                eprintln!(
                    "[developer] No preview picture from {} for post {remote_id}: {error}",
                    site.name
                );
                note_preview_problem(&sha, format!("The preview from {} could not be used: {error} GoonCave tries again later.", site.name), true);
            }
        }
    }
    Ok(untried > SITE_PREVIEWS_PER_BATCH && down.is_empty())
}
