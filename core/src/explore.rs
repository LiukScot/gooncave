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
fn query_text<'a>(q: &'a QueryMap, key: &str, max: usize) -> Result<Option<&'a str>> {
    let value = q.get(key).map(String::as_str);
    if value.is_some_and(|s| s.chars().count() > max) {
        return Err(Error::Invalid(format!("{key} is too long.")));
    }
    Ok(value)
}
fn number(q: &QueryMap, key: &str, default: usize, max: usize) -> Result<usize> {
    q.get(key)
        .map(|s| {
            s.parse::<usize>()
                .ok()
                .filter(|n| *n > 0 && *n <= max)
                .ok_or_else(|| Error::Invalid(format!("{key} must be from 1 through {max}.")))
        })
        .transpose()
        .map(|n| n.unwrap_or(default))
}
fn options(q: &QueryMap) -> Result<Search> {
    let mut s = Search::default();
    s.tags = query_text(q, "tags", 500)?
        .unwrap_or("")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    s.sort = q.get("sort").cloned().unwrap_or(s.sort);
    if !["new", "hot", "popular"].contains(&s.sort.as_str()) {
        return Err(Error::Invalid("Choose New, Hot or Popular.".into()));
    }
    s.window = q.get("window").cloned().unwrap_or(s.window);
    if !["day", "week", "month", "year", "all"].contains(&s.window.as_str()) {
        return Err(Error::Invalid("Choose a supported calendar period.".into()));
    }
    if let Some(d) = q.get("date") {
        s.date = booru_engines::date(d)?;
    }
    s.page = number(q, "page", 1, 1000)?;
    s.limit = number(q, "limit", 40, 100)?;
    Ok(s)
}
async fn require_site(db: &Database, q: &QueryMap) -> Result<Option<Site>> {
    let id = query_text(q, "siteId", 100)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Invalid("Choose a site.".into()))?;
    boorus::site(db, id.into()).await
}
fn remote_id(q: &QueryMap, name: &str) -> Result<String> {
    booru_engines::id(&json!(
        query_text(q, name, 50)?.ok_or_else(|| Error::Invalid(format!("Supply {name}.")))?
    ))
    .map_err(|_| Error::Invalid(format!("Supply a valid {name}.")))
}
pub(crate) async fn media_key(db: &Database) -> Result<Vec<u8>> {
    db.call(|c| {
        let tx = c.transaction()?;
        let saved: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key='core.booru_media_key'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let key =
            saved.unwrap_or_else(|| format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4()));
        tx.execute(
            "INSERT OR IGNORE INTO meta (key,value) VALUES ('core.booru_media_key',?1)",
            [&key],
        )?;
        tx.commit()?;
        Ok(key.into_bytes())
    })
    .await
}
fn signature(key: &[u8], site_id: &str, url: &str) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::sign(&key, format!("{site_id}\0{url}").as_bytes())
        .as_ref()
        .to_vec()
}
pub(crate) fn signed(key: &[u8], site_id: &str, value: &Value) -> Value {
    let Some(raw) = value.as_str() else {
        return Value::Null;
    };
    let sig: String = signature(key, site_id, raw)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let extension = Url::parse(raw)
        .ok()
        .and_then(|u| u.path().rsplit('.').next().map(str::to_lowercase))
        .filter(|s| {
            [
                "jpg", "jpeg", "png", "gif", "webp", "avif", "mp4", "webm", "m4v", "mov",
            ]
            .contains(&s.as_str())
        })
        .unwrap_or_else(|| "bin".into());
    let mut path = Url::parse(&format!("http://localhost/explore/media/file.{extension}")).unwrap();
    path.query_pairs_mut()
        .append_pair("siteId", site_id)
        .append_pair("u", raw)
        .append_pair("s", &sig);
    json!(format!("{}?{}", path.path(), path.query().unwrap()))
}
/// The 32 signature bytes of a 64-digit hex `s` parameter.
fn signature_bytes(sig: &str) -> Option<Vec<u8>> {
    if sig.len() != 64 || !sig.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..64)
        .step_by(2)
        .map(|i| u8::from_str_radix(&sig[i..i + 2], 16).ok())
        .collect()
}
fn verified(key: &[u8], site_id: &str, url: &str, sig: &[u8]) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::verify(&key, format!("{site_id}\0{url}").as_bytes(), sig).is_ok()
}
/// The site and remote address of a `/explore/media` link this core signed with `key`;
/// `None` for any other link.
pub(crate) fn verified_media(key: &[u8], link: &str) -> Option<(String, String)> {
    let url = Url::parse("http://localhost/").ok()?.join(link).ok()?;
    if url.path() != "/explore/media" && !url.path().starts_with("/explore/media/") {
        return None;
    }
    let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let (site, raw) = (q.get("siteId")?, q.get("u")?);
    verified(key, site, raw, &signature_bytes(q.get("s")?)?).then(|| (site.clone(), raw.clone()))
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

/// One site search, kept as `keep` says.
pub(crate) async fn cached_search(
    db: &Database,
    t: &Transport,
    site: &Site,
    s: &Search,
    keep: Keep,
) -> Result<Vec<Value>> {
    let key = format!("search:{}:{s:?}", site.id);
    let (t, site, s) = (t.clone(), site.clone(), s.clone());
    let found = cache::remember(db, &key, keep, move || async move {
        Ok(json!(booru_engines::search(&t, &site, &s).await?))
    })
    .await?;
    serde_json::from_value(found).map_err(|_| Error::Storage("A cached search is damaged.".into()))
}
/// `booru_engines::single`, asked of the site every time because it says whether the owner
/// favorited or voted the post; the saved copy answers when the site cannot be reached.
pub(crate) async fn cached_post(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
) -> Result<Option<Value>> {
    let key = format!("post:{}:{id}", site.id);
    let (t, site, id) = (t.clone(), site.clone(), id.to_owned());
    let post = cache::remember(db, &key, Keep::Fallback, move || async move {
        Ok(json!(booru_engines::single(&t, &site, &id).await?))
    })
    .await?;
    Ok((!post.is_null()).then_some(post))
}
/// `post_text_of`, answered from the cache and refreshed after a day.
pub(crate) async fn cached_post_text(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
) -> Result<Value> {
    let key = format!("text:{}:{id}", site.id);
    let (t, site, id) = (t.clone(), site.clone(), id.to_owned());
    cache::remember(db, &key, Keep::Revalidate(cache::DAY), move || async move {
        post_text_of(&t, &site, &id).await
    })
    .await
}
/// A post's comments, answered from the cache and refreshed after an hour.
pub(crate) async fn cached_comments(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
) -> Result<Vec<Value>> {
    let key = format!("comments:{}:{id}", site.id);
    let (t, site, id) = (t.clone(), site.clone(), id.to_owned());
    let comments = cache::remember(
        db,
        &key,
        Keep::Revalidate(cache::HOUR),
        move || async move { Ok(json!(crate::post_comments::fetch(&t, &site, &id).await?)) },
    )
    .await?;
    serde_json::from_value(comments)
        .map_err(|_| Error::Storage("Cached comments are damaged.".into()))
}
/// `post_pool_navigators`, answered from the cache and refreshed after a day.
pub(crate) async fn cached_pool_navigators(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    known: Option<&str>,
) -> Result<Vec<Value>> {
    let key = format!("pools:{}:{id}", site.id);
    let (t, site, id, known) = (
        t.clone(),
        site.clone(),
        id.to_owned(),
        known.map(str::to_owned),
    );
    let pools = cache::remember(db, &key, Keep::Revalidate(cache::DAY), move || async move {
        Ok(json!(
            post_pool_navigators(&t, &site, &id, known.as_deref()).await?
        ))
    })
    .await?;
    serde_json::from_value(pools).map_err(|_| Error::Storage("Cached pools are damaged.".into()))
}

pub(crate) async fn tagged_post(
    transport: &Transport,
    site: &Site,
    id: &str,
) -> Result<Option<Value>> {
    let Some(mut post) = booru_engines::single(transport, site, id).await? else {
        return Ok(None);
    };
    with_categories(transport, site, id, &mut post).await?;
    Ok(Some(post))
}

/// Gives `post` its tag categories where the site's API sends every tag as general (gelbooru,
/// Rule34): they are on the post's web page. Other engines' posts already carry them.
pub(crate) async fn with_categories(
    transport: &Transport,
    site: &Site,
    id: &str,
    post: &mut Value,
) -> Result<()> {
    if site.engine == "gelbooru" {
        let mut address = site.clone();
        address.base = booru_engines::website(site);
        let mut url = booru_engines::endpoint(&address, "/index.php")?;
        url.query_pairs_mut()
            .append_pair("page", "post")
            .append_pair("s", "view")
            .append_pair("id", id);
        let html = transport
            .text(url, booru_engines::web_headers(site)?)
            .await?;
        post["tags"] = gel_tags(&html)?;
    }
    Ok(())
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
