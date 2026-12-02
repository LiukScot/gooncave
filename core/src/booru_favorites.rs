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
    if site.username.as_ref().is_none_or(|s| s.is_empty())
        || (site.engine != "furaffinity" && site.key.as_ref().is_none_or(|s| s.is_empty()))
        || (matches!(site.engine.as_str(), "furaffinity" | "gelbooru")
            && (writing || site.engine == "furaffinity")
            && site.cookie.as_ref().is_none_or(|s| s.is_empty()))
    {
        return Err(Error::Invalid("Favorites need your account credentials. Save the API key or session cookie in Accounts.".into()));
    }
    Ok(())
}
pub(crate) fn provider(site: &Site) -> String {
    site.public["presetKey"]
        .as_str()
        .unwrap_or(&site.id)
        .to_owned()
}
fn web(site: &Site, path: &str) -> Result<Url> {
    Url::parse(&engines::website(site))
        .and_then(|u| u.join(path))
        .map_err(|_| remote("Check the site's address in Accounts."))
}
fn selector(s: &str) -> Selector {
    Selector::parse(s).unwrap()
}
pub(crate) fn html_page(
    site: &Site,
    target: &Url,
    html: &str,
) -> Result<(Vec<String>, Option<Url>)> {
    let doc = Html::parse_document(html);
    let fa = site.engine == "furaffinity";
    if html.to_ascii_lowercase().contains("cf-chl-")
        || html.to_ascii_lowercase().contains("just a moment")
        || (fa
            && (doc.select(&selector("#pageid-favorites")).next().is_none()
                || doc.select(&selector("#gallery-favorites")).next().is_none()))
        || (!fa && !html.to_ascii_lowercase().contains("favorites"))
    {
        return Err(remote("The site did not return its favorites list. Open the site to complete browser verification, then save a fresh session in Accounts."));
    }
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut next = None;
    if fa {
        for figure in doc.select(&selector("#gallery-favorites figure[id^='sid-']")) {
            let id = engines::id(&json!(figure
                .value()
                .attr("id")
                .unwrap()
                .trim_start_matches("sid-")))?;
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
    }
    if fa {
        for form in doc.select(&selector("form[action]")) {
            let action = form.value().attr("action").unwrap();
            if !action.ends_with("/next") {
                continue;
            }
            let url = target
                .join(action)
                .map_err(|_| remote("The site returned an invalid favorites cursor."))?;
            if url.origin() != target.origin()
                || !url.username().is_empty()
                || url.password().is_some()
                || !url.path().starts_with("/favorites/")
            {
                return Err(remote(
                    "The site returned an unsafe favorites cursor. Sync stopped safely.",
                ));
            }
            next = Some(url);
        }
    }
    for a in doc.select(&selector("a[href]")) {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let Ok(url) = target.join(href) else {
            continue;
        };
        if url.origin() != target.origin() || !url.username().is_empty() || url.password().is_some()
        {
            continue;
        }
        let q: std::collections::HashMap<_, _> = url.query_pairs().collect();
        let post = if fa {
            url.path()
                .strip_prefix("/view/")
                .map(|s| s.trim_end_matches('/').to_owned())
        } else if q.get("page").is_some_and(|s| s == "post")
            && q.get("s").is_some_and(|s| s == "view")
        {
            q.get("id").map(|s| s.to_string())
        } else {
            None
        };
        if let Some(id) = post {
            let id = engines::id(&json!(id))?;
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
        if fa
            && url.path().starts_with("/favorites/")
            && (a.text().collect::<String>().to_lowercase().contains("next")
                || a.value().attr("rel") == Some("next"))
        {
            next = Some(url);
        }
    }
    if ids.len() > PAGE_SIZE * 2 {
        return Err(remote("The favorites page exceeded the supported size."));
    }
    if !fa && ids.is_empty() {
        let text = doc
            .root_element()
            .text()
            .collect::<String>()
            .to_ascii_lowercase();
        if ![
            "no favorites",
            "no favourites",
            "no posts found",
            "no posts were found",
            "don't have any favorites",
            "no images",
        ]
        .iter()
        .any(|phrase| text.contains(phrase))
        {
            return Err(remote("The site did not confirm an empty favorites list. Check the original site's favorites page, then retry sync."));
        }
    }
    Ok((ids, next))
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
fn gone(site: &Site) -> Error {
    Error::Gone(format!(
        "The post was deleted on {}, so it cannot be favorited there.",
        site.name
    ))
}
async fn write(t: &Transport, site: &Site, id: &str, desired: bool) -> Result<()> {
    require(site, true)?;
    let id = engines::id(&json!(id))?;
    if site.engine == "szurubooru" {
        let response = t
            .write(
                engines::endpoint(site, &format!("/api/post/{id}/favorite"))?,
                engines::headers(site, false)?,
                if desired {
                    Method::POST
                } else {
                    Method::DELETE
                },
                None,
            )
            .await?;
        if response.status().is_success() || (!desired && response.status() == 404) {
            return Ok(());
        }
        return Err(crate::booru_http::rejected(response, "The site refused the favorite change. Check your credentials and permissions in Accounts.").await);
    }
    if matches!(site.engine.as_str(), "e621" | "danbooru") {
        let response = t
            .write(
                engines::endpoint(
                    site,
                    &if desired {
                        "/favorites.json".into()
                    } else {
                        format!("/favorites/{id}.json")
                    },
                )?,
                engines::headers(site, false)?,
                if desired {
                    Method::POST
                } else {
                    Method::DELETE
                },
                desired.then(|| urlencoded("post_id", &id)),
            )
            .await?;
        if response.status().is_success() || (!desired && response.status() == 404) {
            return Ok(());
        }
        if desired && response.status() == 422 && api_contains(t, site, &id).await? {
            return Ok(());
        }
        return Err(crate::booru_http::rejected(
            response,
            "The site refused the favorite change. Check your credentials in Accounts and retry.",
        )
        .await);
    }
    if site.engine == "furaffinity" {
        let view = web(site, &format!("/view/{id}/"))?;
        let html = t.text(view.clone(), engines::web_headers(site)?).await?;
        // A submission its artist deleted is in nobody's favorites.
        if fa_missing(&html) {
            return if desired { Err(gone(site)) } else { Ok(()) };
        }
        let (current, action) = fa_action(site, &id, &html)?;
        if current == desired {
            return Ok(());
        }
        let response = t
            .write(action, engines::web_headers(site)?, Method::GET, None)
            .await?;
        if response.status().as_u16() >= 400 {
            return Err(crate::booru_http::rejected(
                response,
                "The site refused the favorite change. Refresh the session in Accounts.",
            )
            .await);
        }
        let html = t.text(view, engines::web_headers(site)?).await?;
        if fa_action(site, &id, &html)?.0 == desired {
            return Ok(());
        }
    } else {
        let mut url = if desired {
            web(site, "/public/addfav.php")?
        } else {
            web(site, "/index.php")?
        };
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("id", &id);
            if !desired {
                q.append_pair("page", "favorites")
                    .append_pair("s", "delete");
            }
        }
        let mut headers = engines::web_headers(site)?;
        if desired {
            headers.insert(
                reqwest::header::HeaderName::from_static("x-requested-with"),
                reqwest::header::HeaderValue::from_static("XMLHttpRequest"),
            );
        }
        let mut response = t
            .write(url.clone(), headers.clone(), Method::GET, None)
            .await?;
        // Adding a favorite twice is a no-op on the site, so a server error is safe to retry.
        for delay in FAVORITE_RETRY_MS {
            if !desired || !matches!(response.status().as_u16(), 500 | 502 | 503 | 504) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            response = t
                .write(url.clone(), headers.clone(), Method::GET, None)
                .await?;
        }
        let response = if desired && response.status() == 404 {
            let mut url = web(site, "/index.php")?;
            url.query_pairs_mut()
                .append_pair("page", "favorites")
                .append_pair("s", "add")
                .append_pair("id", &id);
            t.write(url, headers, Method::GET, None).await?
        } else {
            response
        };
        // A 404 while removing means the favorite is already gone.
        if response.status().as_u16() >= 400 && (desired || response.status() != 404) {
            return Err(crate::booru_http::rejected(
                response,
                "The site refused the favorite change. Refresh the session in Accounts.",
            )
            .await);
        }
        if desired {
            // The newest favorite comes first, so a post just added shows on
            // page 1 once the site has caught up; polling that page keeps the
            // check to a few requests on an account with thousands of favorites.
            for delay in [0].into_iter().chain(FAVORITE_RETRY_MS) {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                if page(t, site, 1, None)
                    .await?
                    .0
                    .iter()
                    .any(|p| p["remoteId"] == id)
                {
                    return Ok(());
                }
            }
        } else {
            // The removal answers with, or redirects to, the account's favorites page;
            // any other page means the session has ended.
            let signed_in = if response.status() == 404 {
                // Nothing to remove.
                true
            } else if response.status().is_redirection() {
                response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|location| location.contains("page=favorites"))
            } else {
                let html = response.text().await.map_err(|_| {
                    remote("The site's answer was interrupted. Check the post on the original site before retrying.")
                })?;
                let page = html_page(site, &url, &html);
                match page {
                    Ok((ids, _)) if ids.contains(&id) => unconfirmed()?,
                    Ok(_) => true,
                    Err(_) => false,
                }
            };
            if signed_in {
                return Ok(());
            }
            return Err(remote(
                "The site did not remove the favorite because its session has ended. Sign in again in Accounts.",
            ));
        }
    }
    unconfirmed()
}
fn unconfirmed<T>() -> Result<T> {
    Err(remote(
        "The favorite change was not confirmed by the site. Sign in again in Accounts and retry.",
    ))
}
fn urlencoded(key: &str, value: &str) -> String {
    let mut u = Url::parse("https://example.org/").unwrap();
    u.query_pairs_mut().append_pair(key, value);
    u.query().unwrap().to_owned()
}

#[cfg(test)]
mod tests;
