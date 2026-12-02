use crate::{
    booru_engines as engines,
    booru_http::{remote, Transport},
    boorus::{self, Site},
    db::Database,
    Error, Result,
};
use axum::{extract::State, Json};
use reqwest::{header::CONTENT_TYPE, Method};
use serde_json::{json, Value};

pub(crate) fn supported(engine: &str) -> bool {
    matches!(engine, "e621" | "danbooru" | "szurubooru")
}

pub(crate) async fn route(
    State(db): State<Database>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let site_id = body["siteId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 100)
        .ok_or_else(|| Error::Invalid("Choose a site to vote on.".into()))?;
    let id = engines::id(&body["remoteId"])
        .map_err(|_| Error::Invalid("Choose a valid post to vote on.".into()))?;
    let score = body["score"]
        .as_i64()
        .filter(|s| (-1..=1).contains(s))
        .ok_or_else(|| Error::Invalid("Choose an up vote, down vote or remove vote.".into()))?;
    let _guard = db.favorites.writes.lock().await;
    let site = boorus::site(&db, site_id.into())
        .await?
        .ok_or_else(|| Error::Invalid("This site is no longer configured.".into()))?;
    set(&Transport::default(), &site, &id, score).await?;
    Ok(Json(json!({"ok":true})))
}

pub(crate) async fn set(t: &Transport, site: &Site, id: &str, score: i64) -> Result<()> {
    if !site.enabled || !supported(&site.engine) || !(-1..=1).contains(&score) {
        return Err(Error::Invalid(
            "Enable a site that supports voting in Accounts.".into(),
        ));
    }
    let username = site
        .username
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::Invalid("Save your username and API key in Accounts before voting.".into())
        })?;
    if site.key.as_deref().is_none_or(str::is_empty) {
        return Err(Error::Invalid(
            "Save your username and API key in Accounts before voting.".into(),
        ));
    }
    let id = engines::id(&json!(id))?;
    let mut headers = engines::headers(site, false)?;
    let (target, method, body) = match site.engine.as_str() {
        "szurubooru" => {
            headers.insert(CONTENT_TYPE, "application/json".parse().unwrap());
            (
                engines::endpoint(site, &format!("/api/post/{id}/score"))?,
                Method::PUT,
                Some(json!({"score":score}).to_string()),
            )
        }
        "e621" => (
            engines::endpoint(site, &format!("/posts/{id}/votes.json"))?,
            if score == 0 {
                Method::DELETE
            } else {
                Method::POST
            },
            (score != 0).then(|| format!("score={score}&no_unvote=true")),
        ),
        "danbooru" if score == 0 => {
            let mut user = engines::endpoint(site, "/users/")?;
            user.path_segments_mut()
                .map_err(|_| remote("Check the site's address in Accounts."))?
                .pop_if_empty()
                .push(&format!("{username}.json"));
            let user = t.json(user, headers.clone()).await?;
            let user_id = engines::id(&user["id"])?;
            let mut lookup = engines::endpoint(site, "/post_votes.json")?;
            lookup
                .query_pairs_mut()
                .append_pair("search[post_id]", &id)
                .append_pair("search[user_id]", &user_id)
                .append_pair("search[is_deleted]", "false")
                .append_pair("limit", "100");
            let found = t.json(lookup, headers.clone()).await?;
            let votes = found.as_array().filter(|v| v.len() <= 100).ok_or_else(|| {
                remote("The site returned an invalid vote list. No vote was removed.")
            })?;
            let mut own = Vec::new();
            for vote in votes {
                let deleted = vote["is_deleted"].as_bool().ok_or_else(|| {
                    remote("The site returned an invalid vote state. No vote was removed.")
                })?;
                if engines::id(&vote["user_id"])? == user_id
                    && engines::id(&vote["post_id"])? == id
                    && !deleted
                {
                    own.push(engines::id(&vote["id"])?);
                }
            }
            if own.is_empty() {
                return Ok(());
            }
            if own.len() != 1 {
                return Err(remote("The site returned conflicting votes. Open the original post to remove your vote."));
            }
            (
                engines::endpoint(site, &format!("/post_votes/{}.json", own[0]))?,
                Method::DELETE,
                None,
            )
        }
        "danbooru" => (
            engines::endpoint(site, &format!("/posts/{id}/votes.json"))?,
            Method::POST,
            Some(format!("score={score}")),
        ),
        _ => return Err(Error::Invalid("This site does not support voting.".into())),
    };
    let response = t.write(target, headers, method, body).await?;
    if response.status().is_success() || (score == 0 && response.status() == 404) {
        return Ok(());
    }
    Err(crate::booru_http::rejected(response, "The site refused the vote. Check your account credentials and voting permissions in Accounts.").await)
}

#[cfg(test)]
mod tests;
