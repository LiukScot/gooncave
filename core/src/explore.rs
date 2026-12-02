use crate::{
    booru_engines::{self, Search},
    booru_http::{self, Transport},
    boorus::{self, Site},
    cache::{self, Keep},
    db::{Database, OWNER_ID},
    Error, Result,
};
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use reqwest::Url;
use ring::hmac;
use rusqlite::OptionalExtension;
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::Semaphore,
    task::JoinSet,
};

mod groups;
mod media;
mod scraping;
use media::*;
pub(crate) use {groups::*, scraping::*};

mod cached;
mod query;
mod signing;
use query::*;
pub(crate) use {cached::*, signing::*};
const MAX_POOLS: usize = 20;
const MAX_POOL_POSTS: usize = 100_000;
const POOL_PAGE_SIZE: usize = 60;
const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
const MAX_VIDEO_BYTES: usize = 500 * 1024 * 1024;
static MEDIA_SLOTS: Semaphore = Semaphore::const_new(4);
/// Other CDNs serve a whole grid of thumbnails in parallel.
static CDN_SLOTS: Semaphore = Semaphore::const_new(16);
static MOTION_SLOTS: Semaphore = Semaphore::const_new(2);

type QueryMap = HashMap<String, String>;
pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/explore/posts", get(search))
        .route("/explore/vote", post(crate::booru_votes::route))
        .route("/explore/post", get(single))
        .route("/explore/post-tags", get(post_tags))
        .route("/explore/post-text", get(post_text))
        .route("/explore/post-comments", get(post_comments))
        .route("/explore/post-relations", get(relations))
        .route("/explore/post-pools", get(post_pools))
        .route("/explore/pool", get(pool_page))
        .route("/explore/media", get(media))
        .route("/explore/media/{filename}", get(media))
        .route(
            "/explore/gallery-matches",
            post(crate::gallery_matches::route),
        )
        .route(
            "/explore/copies",
            post(crate::explore_copies::route)
                .layer(DefaultBodyLimit::max(crate::explore_copies::MAX_BODY_BYTES)),
        )
}
/// Whether the browser loads this site's full files through the core too. Thumbnails and samples
/// of every site go through it, so the cache keeps them; FurAffinity's files need its cookies.
fn proxied(site: &Site) -> bool {
    site.engine == "furaffinity"
}
pub(crate) async fn decorate(
    db: &Database,
    site: &Site,
    mut posts: Vec<Value>,
    key: &[u8],
) -> Result<Vec<Value>> {
    let mut posts = db
        .call(move |c| {
            crate::tags::categorize_general(c, &mut posts)?;
            Ok(posts)
        })
        .await?;
    let keys: Vec<String> = posts
        .iter()
        .map(|p| format!("{}:{}", site.id, p["remoteId"].as_str().unwrap()))
        .collect();
    let read=db.call(move|c|{if keys.is_empty(){return Ok(HashSet::new());}let placeholders=vec!["?";keys.len()].join(",");
 let mut values=vec![OWNER_ID.to_owned()];values.extend(keys);
 let mut s=c.prepare(&format!("SELECT item_key FROM read_marks WHERE user_id=? AND scope='post' AND item_key IN ({placeholders})"))?;
 let rows=s.query_map(rusqlite::params_from_iter(values),|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?;Ok(rows)}).await?;
    let provider = crate::booru_favorites::provider(site);
    let ids: Vec<String> = posts
        .iter()
        .map(|p| p["remoteId"].as_str().unwrap().to_owned())
        .collect();
    let key_site = site.id.clone();
    let (saved, declined) = db.call(move |c| {
        if ids.is_empty() { return Ok((HashMap::new(), HashSet::new())); }
        let declined = crate::favorites::declined(c, &key_site, &ids)?;
        let placeholders = vec!["?"; ids.len()].join(",");
        let mut values = vec![OWNER_ID.to_owned(), provider]; values.extend(ids);
        let mut s = c.prepare(&format!("SELECT fav.remote_id, f.id FROM favorite_items fav JOIN files f ON f.path=fav.file_path JOIN library_folders folders ON folders.id=f.folder_id WHERE fav.user_id=? AND fav.provider=? AND fav.remote_id IN ({placeholders})"))?;
        let rows = s.query_map(rusqlite::params_from_iter(values), |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<HashMap<_,_>>>()?; Ok((rows, declined))
    }).await?;
    for p in &mut posts {
        p["siteId"] = json!(site.id);
        p["favoriteDeclined"] = json!(declined.contains(p["remoteId"].as_str().unwrap()));
        p["siteName"] = json!(site.name);
        p["engine"] = json!(site.engine);
        p["sourceUrl"] = json!(booru_engines::post_url(
            site,
            p["remoteId"].as_str().unwrap()
        )?);
        p["read"] =
            json!(read.contains(&format!("{}:{}", site.id, p["remoteId"].as_str().unwrap())));
        let held = saved.get(p["remoteId"].as_str().unwrap());
        p["libraryFileId"] = json!(held);
        if p["favorited"].is_null() {
            p["favorited"] = json!(held.is_some());
        }
        p["matchPreviewUrl"] = signed(
            key,
            &site.id,
            if p["fileExt"] == "gif" {
                &p["fileUrl"]
            } else if !p["sampleUrl"].is_null() {
                &p["sampleUrl"]
            } else {
                &p["fileUrl"]
            },
        );
        let gif = p["fileExt"]
            .as_str()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
            || p["fileUrl"]
                .as_str()
                .and_then(|raw| Url::parse(raw).ok())
                .is_some_and(|url| crate::media::is_gif(std::path::Path::new(url.path())));
        if gif {
            p["motionThumbnailUrl"] = signed(key, &site.id, &p["fileUrl"])
                .as_str()
                .map_or(Value::Null, |link| json!(format!("{link}&motion=1")));
        }
        let fields: &[&str] = if proxied(site) {
            &["previewUrl", "sampleUrl", "fileUrl"]
        } else {
            &["previewUrl", "sampleUrl"]
        };
        for field in fields {
            p[*field] = signed(key, &site.id, &p[*field]);
        }
    }
    Ok(posts)
}
/// One post of each site in turn, each site in its own order. Every post is kept: FurAffinity
/// answers with its own page size, which can be larger than the one asked for.
fn alternate(ids: &[String], by_site: &HashMap<String, Vec<Value>>) -> Vec<Value> {
    let longest = by_site.values().map(Vec::len).max().unwrap_or(0);
    (0..longest)
        .flat_map(|index| {
            ids.iter()
                .filter_map(move |id| by_site.get(id).and_then(|posts| posts.get(index)))
        })
        .cloned()
        .collect()
}
async fn search(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Json<Value>> {
    let s = options(&q)?;
    let wanted = query_text(&q, "sites", 2000)?.map(|v| {
        v.split(|c: char| c == ',' || c.is_whitespace())
            .collect::<HashSet<_>>()
    });
    let sites: Vec<_> = boorus::sites(&db)
        .await?
        .into_iter()
        .filter(|site| {
            site.enabled
                && wanted.as_ref().is_none_or(|w| w.contains(site.id.as_str()))
                && (!matches!(site.engine.as_str(), "furaffinity" | "shimmie") || s.sort == "new")
                && (site.engine != "furaffinity" || s.tags.is_empty())
        })
        .collect();
    let ids: Vec<_> = sites.iter().map(|s| s.id.clone()).collect();
    let mut jobs = JoinSet::new();
    let slots = Arc::new(Semaphore::new(4));
    for site in sites {
        let s = s.clone();
        let slots = slots.clone();
        let db = db.clone();
        jobs.spawn(async move {
            let _slot = slots.acquire().await.expect("owned semaphore");
            let result = cached_search(&db, &Transport::default(), &site, &s, Keep::Fallback).await;
            (site, result)
        });
    }
    let key = media_key(&db).await?;
    let mut by_site = HashMap::new();
    let mut errors = Vec::new();
    while let Some(job) = jobs.join_next().await {
        let (site, result) =
            job.map_err(|_| booru_http::remote("The search was interrupted. Try again."))?;
        match result {
            Ok(found) => {
                by_site.insert(site.id.clone(), decorate(&db, &site, found, &key).await?);
            }
            Err(e) => errors.push(booru_http::site_error(&site.id, &site.name, &e.to_string())),
        }
    }
    let mut posts = Vec::new();
    if s.sort == "new" {
        posts = alternate(&ids, &by_site);
    } else {
        for id in &ids {
            if let Some(found) = by_site.remove(id) {
                posts.extend(found);
            }
        }
        posts.sort_by(|a, b| {
            b["score"]
                .as_f64()
                .unwrap_or(0.)
                .total_cmp(&a["score"].as_f64().unwrap_or(0.))
        });
    }
    Ok(Json(json!({"posts":posts,"siteErrors":errors,"sites":ids})))
}
async fn single(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let Some(post) = cached_post(&db, &Transport::default(), &site, &id).await? else {
        return Ok(crate::files::not_found("Post"));
    };
    let key = media_key(&db).await?;
    let post = decorate(&db, &site, vec![post], &key).await?.remove(0);
    Ok(Json(json!({"post":post})).into_response())
}
async fn post_tags(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let (t, held, held_id) = (Transport::default(), site.clone(), id.clone());
    let post = cache::remember(
        &db,
        &format!("tags:{}:{id}", site.id),
        Keep::Revalidate(cache::DAY),
        move || async move { Ok(json!(tagged_post(&t, &held, &held_id).await?)) },
    )
    .await?;
    if post.is_null() {
        return Ok(crate::files::not_found("Post"));
    }
    let file = if proxied(&site) {
        signed(&media_key(&db).await?, &site.id, &post["fileUrl"])
    } else {
        post["fileUrl"].clone()
    };
    Ok(Json(json!({"tags":post["tags"],"fileUrl":file})).into_response())
}

async fn post_text(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let text = match cached_post_text(&db, &Transport::default(), &site, &id).await {
        // A post removed from the site has no text, and asking again will not change that.
        Err(error) if booru_http::is_not_found(&error) => json!({"title":null,"description":null}),
        text => text?,
    };
    Ok(Json(text).into_response())
}
/// The `title` and `description` a site gives a post; null on engines that have none.
pub(crate) async fn post_text_of(t: &Transport, site: &Site, id: &str) -> Result<Value> {
    // A favorite's id can come from another device through the sync folder.
    let id = booru_engines::id(&json!(id))?;
    if site.engine == "furaffinity" {
        let p = booru_engines::single(t, site, &id).await?;
        return Ok(
            json!({"title":p.as_ref().map(|p|p["title"].clone()),"description":p.as_ref().map(|p|p["description"].clone())}),
        );
    }
    if site.engine == "e621" {
        let post = booru_engines::e621_post(t, site, &id).await?;
        let description = post.and_then(|p| {
            crate::post_text::dtext_to_markdown(p["description"].as_str(), &site.base)
        });
        return Ok(json!({"title":null,"description":description}));
    }
    if site.engine == "philomena" {
        let p = t
            .json(
                booru_engines::endpoint(site, &format!("/api/v1/json/images/{id}"))?,
                booru_engines::headers(site, false)?,
            )
            .await?;
        return Ok(json!({"title":null,"description":p["image"]["description"]}));
    }
    Ok(json!({"title":null,"description":null}))
}
async fn post_comments(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    if !crate::post_comments::supported(&site.engine) {
        return Ok(Json(json!({"supported":false,"comments":[]})).into_response());
    }
    let comments = cached_comments(&db, &Transport::default(), &site, &id).await?;
    Ok(Json(json!({"supported":true,"comments":comments})).into_response())
}
async fn relations(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let children = match q.get("hasChildren").map(String::as_str) {
        None | Some("false") => false,
        Some("true") => true,
        _ => return Err(Error::Invalid("hasChildren must be true or false.".into())),
    };
    let parent = q
        .get("parentId")
        .map(|_| remote_id(&q, "parentId"))
        .transpose()?;
    Ok(Json(
        json!({"posts": group(&db, &Transport::default(), &site, &id, parent, children).await?}),
    )
    .into_response())
}
#[cfg(test)]
mod tests;
