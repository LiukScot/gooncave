//! Adding and removing favorites on a site, confirmed by reading them back.

use super::*;

pub(super) fn gone(site: &Site) -> Error {
    Error::Gone(format!(
        "The post was deleted on {}, so it cannot be favorited there.",
        site.name
    ))
}
pub(super) async fn write(t: &Transport, site: &Site, id: &str, desired: bool) -> Result<()> {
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
pub(super) fn unconfirmed<T>() -> Result<T> {
    Err(remote(
        "The favorite change was not confirmed by the site. Sign in again in Accounts and retry.",
    ))
}
pub(super) fn urlencoded(key: &str, value: &str) -> String {
    let mut u = Url::parse("https://example.org/").unwrap();
    u.query_pairs_mut().append_pair(key, value);
    u.query().unwrap().to_owned()
}
