use crate::{
    booru_engines::{self as engines, Search},
    booru_http::{remote, Transport},
    boorus::Site,
    Error, Result,
};
use reqwest::{Method, Url};
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::collections::HashSet;

mod html;
mod writes;
pub(crate) use html::*;
use writes::*;

pub(crate) const PAGE_LIMIT: usize = 1000;
pub(crate) const PAGE_SIZE: usize = 50;
/// Waits before sending an add-favorite again after a server error, and
/// before re-reading the list while the site has not shown the new favorite yet.
#[cfg(not(test))]
const FAVORITE_RETRY_MS: [u64; 2] = [500, 1_500];
#[cfg(test)]
const FAVORITE_RETRY_MS: [u64; 2] = [0, 0];
pub(crate) fn supported(engine: &str) -> bool {
    matches!(
        engine,
        "e621" | "danbooru" | "gelbooru" | "furaffinity" | "szurubooru"
    )
}
pub(crate) fn require(site: &Site, writing: bool) -> Result<()> {
    if !site.enabled || !supported(&site.engine) {
        return Err(Error::Invalid(
            "Enable a site that supports favorites in Accounts.".into(),
        ));
    }
    if missing(site, writing).is_some() {
        return Err(Error::Invalid("Favorites need your account credentials. Save the API key or session cookie in Accounts.".into()));
    }
    Ok(())
}
/// The credential `site` lacks to read its favorites, or also to change them when `writing`.
pub(crate) fn missing(site: &Site, writing: bool) -> Option<String> {
    let blank = |value: &Option<String>| value.as_ref().is_none_or(|s| s.is_empty());
    if site.engine == "furaffinity" {
        return (blank(&site.username) || blank(&site.cookie))
            .then(|| "Sign in to FurAffinity first.".into());
    }
    let user = if site.engine == "gelbooru" {
        "User ID"
    } else {
        "username"
    };
    match (blank(&site.username), blank(&site.key)) {
        (true, true) => return Some(format!("Add your {user} and API key.")),
        (true, false) => return Some(format!("Add your {user}.")),
        (false, true) => return Some("Add your API key.".into()),
        (false, false) => {}
    }
    (writing && site.engine == "gelbooru" && blank(&site.cookie))
        .then(|| "Sign in to add and remove favorites.".into())
}
pub(crate) fn provider(site: &Site) -> String {
    site.public["presetKey"]
        .as_str()
        .unwrap_or(&site.id)
        .to_owned()
}
/// Whether nothing follows a page of `page`. Gelbooru engines leave deleted posts out of a page,
/// so a short page there can still link to a next one.
pub(crate) fn last_page(site: &Site, posts: &[Value], next: Option<&Url>) -> bool {
    match site.engine.as_str() {
        "furaffinity" => next.is_none(),
        _ => posts.len() < PAGE_SIZE && next.is_none(),
    }
}
pub(crate) async fn page(
    t: &Transport,
    site: &Site,
    page: usize,
    cursor: Option<Url>,
) -> Result<(Vec<Value>, Option<Url>)> {
    require(site, false)?;
    if matches!(site.engine.as_str(), "e621" | "danbooru" | "szurubooru") {
        return Ok((
            engines::search(
                t,
                site,
                &Search {
                    tags: vec![format!("fav:{}", site.username.as_ref().unwrap())],
                    page,
                    limit: PAGE_SIZE,
                    ..Default::default()
                },
            )
            .await?,
            None,
        ));
    }
    let target = if site.engine == "furaffinity" {
        match cursor {
            Some(url) => url,
            None => {
                let mut u = web(site, "/favorites/")?;
                u.path_segments_mut()
                    .map_err(|_| remote("Invalid site address."))?
                    .pop_if_empty()
                    .push(site.username.as_ref().unwrap())
                    .push("");
                u
            }
        }
    } else {
        let mut u = web(site, "/index.php")?;
        u.query_pairs_mut()
            .append_pair("page", "favorites")
            .append_pair("s", "view")
            .append_pair("id", site.username.as_ref().unwrap())
            .append_pair("pid", &((page - 1) * PAGE_SIZE).to_string());
        u
    };
    let html = t.text(target.clone(), engines::web_headers(site)?).await?;
    let (ids, next) = html_page(site, &target, &html)?;
    Ok((
        ids.into_iter()
            .map(|id| json!({"remoteId":id,"fileUrl":null}))
            .collect(),
        next,
    ))
}
/// Whether the post is among the account's favorites, in one search.
async fn api_contains(t: &Transport, site: &Site, id: &str) -> Result<bool> {
    let posts = engines::search(
        t,
        site,
        &Search {
            tags: vec![
                format!("fav:{}", site.username.as_ref().unwrap()),
                format!("id:{id}"),
            ],
            page: 1,
            limit: 1,
            ..Default::default()
        },
    )
    .await?;
    Ok(posts.iter().any(|p| p["remoteId"] == id))
}
fn fa_missing(html: &str) -> bool {
    html.to_ascii_lowercase().contains("not in our database")
}
fn fa_action(site: &Site, id: &str, html: &str) -> Result<(bool, Url)> {
    let base = web(site, &format!("/view/{id}/"))?;
    let doc = Html::parse_document(html);
    for a in doc.select(&selector("a[href]")) {
        let Ok(url) = base.join(a.value().attr("href").unwrap()) else {
            continue;
        };
        if url.origin() != base.origin() || !url.username().is_empty() || url.password().is_some() {
            continue;
        }
        for (path, current) in [
            (format!("/fav/{id}/"), false),
            (format!("/unfav/{id}/"), true),
        ] {
            if url.path() == path
                && url
                    .query_pairs()
                    .any(|(key, value)| key == "key" && !value.is_empty())
            {
                return Ok((current, url));
            }
        }
    }
    Err(remote(
        "The site did not expose a favorite action. Save a fresh session cookie in Accounts.",
    ))
}
/// Adds or removes the post from the account's favorites. Adding a post the site has deleted
/// fails with [`Error::Gone`].
pub(crate) async fn set(t: &Transport, site: &Site, id: &str, desired: bool) -> Result<()> {
    match write(t, site, id, desired).await {
        // A site refuses, or quietly ignores, a favorite on a post it has deleted.
        Err(Error::Remote(message)) if desired => match engines::single(t, site, id).await {
            Ok(None) => Err(gone(site)),
            _ => Err(Error::Remote(message)),
        },
        other => other,
    }
}
#[cfg(test)]
mod tests;
