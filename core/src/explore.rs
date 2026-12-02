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
/// Whether the site files posts under a parent, so asking it for a group can find one.
pub(crate) fn has_groups(site: &Site) -> bool {
    matches!(
        site.engine.as_str(),
        "e621" | "danbooru" | "gelbooru" | "moebooru" | "sankaku"
    )
}
/// The posts filed under `parent` (or under `id` when it has none), the parent first.
/// Empty when the site has no such groups or the group would hold fewer than two posts.
pub(crate) async fn group(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    parent: Option<String>,
    children: bool,
) -> Result<Vec<Value>> {
    if !has_groups(site) {
        return Ok(Vec::new());
    }
    if parent.is_none()
        && !children
        && matches!(site.engine.as_str(), "e621" | "danbooru" | "moebooru")
    {
        return Ok(Vec::new());
    }
    let own_children = parent.is_some() && children;
    let root = parent.unwrap_or_else(|| id.to_owned());
    let (t, held, held_id, held_root) = (t.clone(), site.clone(), id.to_owned(), root.clone());
    let posts = cache::remember(
        db,
        &format!("relations:{}:{id}:{root}:{own_children}", site.id),
        Keep::Revalidate(cache::DAY),
        move || async move {
            Ok(json!(
                group_posts(&t, &held, &held_id, &held_root, own_children).await?
            ))
        },
    )
    .await?;
    let posts: Vec<Value> = serde_json::from_value(posts)
        .map_err(|_| Error::Storage("A cached post group is damaged.".into()))?;
    let key = media_key(db).await?;
    let mut posts = decorate(db, site, posts, &key).await?;
    for p in &mut posts {
        p["isParent"] = json!(p["remoteId"] == root);
        p["isCurrent"] = json!(p["remoteId"] == id);
    }
    Ok(posts)
}
/// The site's posts of one group, undecorated, the parent first; empty under two posts.
async fn group_posts(
    t: &Transport,
    site: &Site,
    id: &str,
    root: &str,
    own_children: bool,
) -> Result<Vec<Value>> {
    let mut posts: Vec<Value> = Vec::new();
    for tags in group_searches(&site.engine, id, root, own_children) {
        let s = Search {
            tags,
            limit: 40,
            ..Default::default()
        };
        for p in booru_engines::search(t, site, &s).await? {
            if !posts.iter().any(|known| known["remoteId"] == p["remoteId"]) {
                posts.push(p);
            }
        }
    }
    if !posts.iter().any(|p| p["remoteId"] == root) {
        if let Some(p) = booru_engines::single(t, site, root).await? {
            posts.insert(0, p);
        }
    }
    posts.sort_by_key(|p| p["remoteId"] != root);
    if posts.len() < 2 {
        posts.clear();
    }
    Ok(posts)
}
/// The searches that find a group: the posts under `root`, and with `own_children` also the
/// posts under `id`, which a post that is both a child and a parent has.
fn group_searches(engine: &str, id: &str, root: &str, own_children: bool) -> Vec<Vec<String>> {
    // e621's parent: leaves out the parent itself, and one search with `~` (any of) costs less
    // than several.
    if engine == "e621" {
        let mut tags = vec![format!("~id:{root}"), format!("~parent:{root}")];
        if own_children {
            tags.push(format!("~parent:{id}"));
        }
        return vec![tags];
    }
    let mut searches = vec![vec![format!("parent:{root}")]];
    if own_children {
        searches.push(vec![format!("parent:{id}")]);
    }
    searches
}
#[derive(Clone)]
struct Pool {
    id: String,
    name: String,
    ids: Vec<String>,
}
fn pool(v: &Value) -> Result<Pool> {
    let id = booru_engines::id(&v["id"])?;
    let name = v["name"]
        .as_str()
        .filter(|s| s.len() <= 2000)
        .ok_or_else(|| booru_http::remote("The site returned an invalid pool name."))?;
    let ids = v["post_ids"]
        .as_array()
        .filter(|a| a.len() <= MAX_POOL_POSTS)
        .ok_or_else(|| {
            booru_http::remote("The site's pool exceeds the supported size or has no page order.")
        })?;
    // Boorus store pool names with underscores for spaces.
    let name = match name.replace('_', " ").trim() {
        "" => format!("Pool {id}"),
        name => name.to_owned(),
    };
    Ok(Pool {
        id,
        name,
        ids: ids.iter().map(booru_engines::id).collect::<Result<_>>()?,
    })
}
async fn read_pool(t: &Transport, site: &Site, id: &str) -> Result<Pool> {
    pool(
        &t.json(
            booru_engines::endpoint(site, &format!("/pools/{id}.json"))?,
            booru_engines::headers(site, false)?,
        )
        .await?,
    )
}
/// What a subscription keeps of a pool: its ID as the site spells it, name, page count and the
/// first page's preview.
pub(crate) async fn pool_summary(
    t: &Transport,
    site: &Site,
    id: &str,
) -> Result<(String, String, usize, Option<String>)> {
    let pool = read_pool(t, site, id).await?;
    let first = booru_engines::by_ids(t, site, &pool.ids[..pool.ids.len().min(1)]).await?;
    let cover = first
        .first()
        .and_then(|p| p["previewUrl"].as_str().or(p["sampleUrl"].as_str()))
        .map(str::to_owned);
    Ok((pool.id, pool.name, pool.ids.len(), cover))
}
async fn post_pools(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let known = query_text(&q, "poolIds", 500)?;
    let pools = cached_pool_navigators(&db, &Transport::default(), &site, &id, known).await?;
    Ok(Json(json!({"pools":pools})).into_response())
}
/// The pools a post is a page of, each with the pages either side of it.
/// `known` is the e621 pool list the caller already read, comma-separated; it saves a post read.
pub(crate) async fn post_pool_navigators(
    t: &Transport,
    site: &Site,
    id: &str,
    known: Option<&str>,
) -> Result<Vec<Value>> {
    if !matches!(site.engine.as_str(), "e621" | "danbooru") {
        return Ok(Vec::new());
    }
    let pools = if site.engine == "danbooru" {
        let mut url = booru_engines::endpoint(site, "/pools.json")?;
        url.query_pairs_mut()
            .append_pair("search[post_ids_include_any]", id)
            .append_pair("limit", &MAX_POOLS.to_string());
        let v = t.json(url, booru_engines::headers(site, false)?).await?;
        let pools = v
            .as_array()
            .filter(|a| a.len() <= MAX_POOLS)
            .ok_or_else(|| booru_http::remote("The site returned an invalid pool list."))?;
        pools.iter().map(pool).collect::<Result<Vec<_>>>()?
    } else {
        let ids = if let Some(raw) = known {
            raw.split(',')
                .filter(|s| !s.is_empty())
                .map(|s| booru_engines::id(&json!(s)))
                .collect::<Result<Vec<_>>>()?
        } else {
            let post = booru_engines::single(t, site, id).await?;
            post.map(|p| {
                p["poolIds"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(booru_engines::id)
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default()
        };
        if ids.len() > MAX_POOLS {
            return Err(Error::Invalid("Too many pools for one post.".into()));
        }
        let mut pools = Vec::new();
        for pool_id in ids {
            pools.push(read_pool(t, site, &pool_id).await?);
        }
        pools
    };
    let navigators:Vec<_>=pools.into_iter().filter_map(|p|p.ids.iter().position(|p|p==id).map(|index|json!({"poolId":p.id,"siteId":site.id,"siteName":site.name,"name":p.name,"position":index+1,"postCount":p.ids.len(),"prevId":index.checked_sub(1).and_then(|i|p.ids.get(i)),"nextId":p.ids.get(index+1)}))).collect();
    Ok(navigators)
}
async fn pool_page(State(db): State<Database>, Query(q): Query<QueryMap>) -> Result<Response> {
    let id = remote_id(&q, "poolId")?;
    let page = number(&q, "page", 1, 1000)?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    if !matches!(site.engine.as_str(), "e621" | "danbooru") {
        return Ok(crate::files::not_found("Pool"));
    }
    let (t, held, held_id) = (Transport::default(), site.clone(), id.clone());
    let answer = cache::remember(
        &db,
        &format!("pool:{}:{id}:{page}", site.id),
        Keep::Fallback,
        move || async move {
            let pool = read_pool(&t, &held, &held_id).await?;
            let ids: Vec<_> = pool
                .ids
                .iter()
                .skip((page - 1) * POOL_PAGE_SIZE)
                .take(POOL_PAGE_SIZE)
                .cloned()
                .collect();
            let posts = booru_engines::by_ids(&t, &held, &ids).await?;
            Ok(json!({"id": pool.id, "name": pool.name, "ids": pool.ids, "posts": posts}))
        },
    )
    .await?;
    let damaged = || Error::Storage("A cached pool page is damaged.".into());
    let pool = Pool {
        id: answer["id"].as_str().ok_or_else(damaged)?.to_owned(),
        name: answer["name"].as_str().ok_or_else(damaged)?.to_owned(),
        ids: serde_json::from_value(answer["ids"].clone()).map_err(|_| damaged())?,
    };
    let posts: Vec<Value> =
        serde_json::from_value(answer["posts"].clone()).map_err(|_| damaged())?;
    let key = media_key(&db).await?;
    let mut posts = decorate(&db, &site, posts, &key).await?;
    for p in &mut posts {
        p["position"] = json!(pool.ids.iter().position(|id| p["remoteId"] == *id).unwrap() + 1);
    }
    Ok(Json(json!({"poolId":pool.id,"siteId":site.id,"siteName":site.name,"name":pool.name,"postCount":pool.ids.len(),"page":page,"pageSize":POOL_PAGE_SIZE,"posts":posts,"postIds":pool.ids})).into_response())
}
async fn media(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
    request: axum::extract::Request,
) -> Result<Response> {
    let raw = query_text(&q, "u", 8000)?
        .ok_or_else(|| Error::Invalid("The media address is missing.".into()))?;
    let sig = query_text(&q, "s", 64)?
        .and_then(signature_bytes)
        .ok_or_else(|| Error::Invalid("The media link is incomplete. Search again.".into()))?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    if !verified(&media_key(&db).await?, &site.id, raw, &sig) {
        return Ok((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"This media link is invalid. Search again to load the post."})),
        )
            .into_response());
    }
    let url = booru_http::url(raw)?;
    let mut headers = booru_engines::headers(&site, true)?;
    let motion = q.get("motion").is_some_and(|value| value == "1");
    let range = request.headers().get(header::RANGE).cloned();
    let key = format!(
        "media:{}:{raw}{}",
        site.id,
        if motion { "#motion" } else { "" }
    );
    if range.is_none() {
        if let Some(entry) = cache::get(&db, &key).await? {
            return Ok(picture(entry.mime, entry.bytes.into()));
        }
    }
    if motion {
        let _slot = MOTION_SLOTS
            .acquire()
            .await
            .map_err(|_| booru_http::remote("The thumbnail request was cancelled."))?;
        let response = Transport::default().download(url, headers).await?;
        let (mime, bytes) = motion_preview(response, &db.library().temp).await?;
        return Ok(kept(&db, &key, mime, bytes));
    }
    if let Some(range) = range.clone() {
        headers.insert(header::RANGE, range);
    }
    let slot = if proxied(&site) {
        &MEDIA_SLOTS
    } else {
        &CDN_SLOTS
    }
    .acquire()
    .await
    .map_err(|_| booru_http::remote("The media request was cancelled."))?;
    // A whole picture or a playing video can take longer than a page; only a stalled one fails.
    let response = Transport::default().download(url, headers).await?;
    let status = response.status();
    let h = response.headers().clone();
    let mime = h
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or("");
    let allowed = matches!(
        mime,
        "image/jpeg"
            | "image/png"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "video/mp4"
            | "video/webm"
            | "video/quicktime"
    );
    if !allowed {
        return Err(booru_http::remote("The provider did not return a supported image or video. Open its original post to check availability."));
    }
    let max = if mime.starts_with("video/") {
        MAX_VIDEO_BYTES
    } else {
        MAX_IMAGE_BYTES
    };
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(booru_http::remote(
            "This media file exceeds the supported size. Open the original post.",
        ));
    }
    // Pictures are kept whole; videos stream, in ranges, without being kept.
    if range.is_none() && status == StatusCode::OK && mime.starts_with("image/") {
        let mime = mime.to_owned();
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| booru_http::remote("The media download was interrupted."))?
        {
            if bytes.len() + chunk.len() > max {
                return Err(booru_http::remote("Media size limit exceeded"));
            }
            bytes.extend_from_slice(&chunk);
        }
        drop(slot);
        return Ok(kept(&db, &key, mime, bytes));
    }
    // A stream lasts as long as the video plays: it must not keep a slot from the tiles.
    drop(slot);
    let stream = futures_util::stream::try_unfold(
        (response, 0usize),
        move |(mut response, size)| async move {
            let chunk = response
                .chunk()
                .await
                .map_err(|_| std::io::Error::other("Media download interrupted"))?;
            match chunk {
                Some(chunk) if size + chunk.len() <= max => {
                    let next = size + chunk.len();
                    Ok(Some((chunk, (response, next))))
                }
                Some(_) => Err(std::io::Error::other("Media size limit exceeded")),
                None => Ok(None),
            }
        },
    );
    let mut result = (status, Body::from_stream(stream)).into_response();
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(value) = h.get(&name) {
            result.headers_mut().insert(name, value.clone());
        }
    }
    result.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline"),
    );
    if status == StatusCode::OK {
        result.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(SIGNED_MEDIA_CACHE),
        );
    }
    Ok(result)
}

/// A signed link always names the same file, so the webview keeps it and a grid seen before
/// loads without asking the core again.
const SIGNED_MEDIA_CACHE: &str = "private, max-age=2592000, immutable";

/// A whole picture or motion preview of a signed link.
fn picture(mime: String, bytes: axum::body::Bytes) -> Response {
    let mut response = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(SIGNED_MEDIA_CACHE),
    );
    response
}

/// Answers with media and keeps it in the cache once the answer is on its way.
fn kept(db: &Database, key: &str, mime: String, bytes: Vec<u8>) -> Response {
    let bytes = axum::body::Bytes::from(bytes);
    let (db, key, saved, kind) = (db.clone(), key.to_owned(), bytes.clone(), mime.clone());
    tokio::spawn(async move {
        // The picture still shows when it cannot be kept.
        if let Err(error) = cache::put(&db, &key, "media", &kind, &saved).await {
            eprintln!("[developer] Cannot keep a picture in the cache: {error}");
        }
    });
    picture(mime, bytes)
}

/// The video a GIF plays as in a grid: its type and bytes.
async fn motion_preview(
    mut response: reqwest::Response,
    temp: &std::path::Path,
) -> Result<(String, Vec<u8>)> {
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|length| length > MAX_IMAGE_BYTES as u64)
    {
        return Err(booru_http::remote(
            "The animated preview is unavailable. Open the original post.",
        ));
    }
    tokio::fs::create_dir_all(temp).await?;
    let work = tempfile::tempdir_in(temp)?;
    let gif = work.path().join("source.gif");
    let mut file = tokio::fs::File::create(&gif).await?;
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| booru_http::remote("The animated preview download was interrupted."))?
    {
        size += chunk.len();
        if size > MAX_IMAGE_BYTES {
            return Err(booru_http::remote(
                "The animated preview is too large. Open the original post.",
            ));
        }
        file.write_all(&chunk).await?;
    }
    // Tokio finishes writes in the background; without this the file read next can still be empty.
    file.flush().await?;
    drop(file);
    let mut header = [0; 6];
    let mut source = tokio::fs::File::open(&gif).await?;
    if source.read_exact(&mut header).await.is_err() || !matches!(&header, b"GIF87a" | b"GIF89a") {
        return Err(booru_http::remote(
            "The provider did not return a GIF. Open the original post.",
        ));
    }
    drop(source);
    let extension = crate::media::motion_extension();
    let output = work.path().join(format!("preview.{extension}"));
    crate::media::encode_motion(&gif, &output, false).await?;
    if tokio::fs::metadata(&output).await?.len() > MAX_IMAGE_BYTES as u64 {
        return Err(booru_http::remote(
            "The animated preview is too large. Open the original post.",
        ));
    }
    let mime = if extension == "mp4" {
        "video/mp4"
    } else {
        "video/webm"
    };
    Ok((mime.to_owned(), tokio::fs::read(output).await?))
}
fn selector(raw: &str) -> Selector {
    Selector::parse(raw).expect("static selector")
}
fn challenge(html: &str) -> Result<()> {
    let marker = [
        "cf-chl-",
        "Just a moment",
        "Checking your browser",
        "cf-turnstile",
    ]
    .into_iter()
    .find(|s| html.contains(s));
    if let Some(marker) = marker {
        eprintln!(
            "[developer] a FurAffinity page was taken for Cloudflare's check: it contains {marker} and is {} characters long",
            html.len()
        );
        return Err(booru_http::captcha());
    }
    Ok(())
}
fn fa_tags(raw: Option<&str>) -> Vec<Value> {
    let mut tags: HashMap<String, String> = HashMap::new();
    for token in raw.unwrap_or("").split_whitespace() {
        let (raw, c) = if let Some(s) = token.strip_prefix("u_") {
            (s.trim_start_matches('_'), "artist")
        } else if let Some(s) = token.strip_prefix("s_") {
            (s, "species")
        } else if let Some(s) = token
            .strip_prefix("c_")
            .or_else(|| token.strip_prefix("t_"))
        {
            (s, "meta")
        } else {
            (token, "general")
        };
        if ["all", "unspecified_any"].contains(&raw) {
            continue;
        }
        let name = crate::tags::normalize(raw);
        if name.is_empty() {
            continue;
        }
        let priority = |c: &str| match c {
            "artist" => 3,
            "species" => 2,
            "meta" => 1,
            _ => 0,
        };
        if tags
            .get(&name)
            .is_none_or(|old| priority(c) > priority(old))
        {
            tags.insert(name, c.to_owned());
        }
    }
    let mut tags: Vec<_> = tags
        .into_iter()
        .map(|(tag, category)| json!({"tag":tag,"category":category}))
        .collect();
    tags.sort_by(|a, b| a["tag"].as_str().cmp(&b["tag"].as_str()));
    tags
}
fn fa_url(raw: Option<&str>) -> Result<Value> {
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return Ok(Value::Null);
    };
    let raw = if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.into()
    };
    let mut url = booru_http::url(&raw)
        .map_err(|_| booru_http::remote("FurAffinity returned an invalid media address."))?;
    if !url
        .host_str()
        .is_some_and(|h| h == "furaffinity.net" || h.ends_with(".furaffinity.net"))
    {
        return Err(booru_http::remote(
            "FurAffinity returned media from an unexpected address.",
        ));
    }
    url.set_scheme("https").unwrap();
    Ok(json!(url.as_str()))
}
pub(crate) fn fa_listing(_site: &Site, html: &str) -> Result<Vec<Value>> {
    fa_list(html, "#pageid-browse")
}
pub(crate) fn fa_list(html: &str, container: &str) -> Result<Vec<Value>> {
    challenge(html)?;
    let doc = Html::parse_document(html);
    if doc.select(&selector(container)).next().is_none() {
        return Err(booru_http::remote(
            "FurAffinity did not return the requested list. Save a fresh session in Accounts and retry.",
        ));
    }
    let mut posts = Vec::new();
    for figure in doc.select(&selector("figure[id^='sid-']")) {
        let id = booru_engines::id(&json!(figure
            .value()
            .attr("id")
            .unwrap()
            .trim_start_matches("sid-")))?;
        let image = figure.select(&selector("img")).next().ok_or_else(|| {
            booru_http::remote("FurAffinity returned a post without a thumbnail.")
        })?;
        let url = fa_url(image.value().attr("src"))?;
        let artist = figure
            .select(&selector("a[href^='/user/']"))
            .next()
            .and_then(|a| a.value().attr("href"))
            .map(|s| {
                s.trim_start_matches("/user/")
                    .trim_end_matches('/')
                    .to_owned()
            });
        let dimension = |key| {
            image
                .value()
                .attr(key)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| *n > 0)
        };
        let rating = figure.value().classes().find_map(|c| {
            c.strip_prefix("r-")
                .filter(|s| ["general", "mature", "adult"].contains(s))
        });
        posts.push(json!({"remoteId":id,"previewUrl":url,"sampleUrl":url,"fileUrl":null,"width":dimension("data-width"),"height":dimension("data-height"),"score":null,"rating":rating,"md5":null,"createdAt":null,"tags":fa_tags(image.value().attr("data-tags")),"favCount":null,"uploader":artist,"fileExt":null,"fileSize":null,"favorited":null,"voted":null,"parentId":null,"hasChildren":false,"poolIds":[]}));
        if posts.len() > 100 {
            return Err(booru_http::remote("FurAffinity returned too many posts."));
        }
    }
    Ok(posts)
}
pub(crate) fn fa_submission(_site: &Site, id: &str, html: &str) -> Result<Value> {
    challenge(html)?;
    let doc = Html::parse_document(html);
    let media=doc.select(&selector("#submissionImg, #flash_embed")).next().ok_or_else(||booru_http::remote("FurAffinity did not return a viewable submission. Open the original post to check availability."))?;
    let file = fa_url(
        media
            .value()
            .attr("data-fullview-src")
            .or_else(|| media.value().attr("data"))
            .or_else(|| media.value().attr("src")),
    )?;
    let text = |s: &str| {
        doc.select(&selector(s))
            .next()
            .map(|e| e.text().collect::<Vec<_>>().join(" ").trim().to_owned())
    };
    Ok(
        json!({"remoteId":id,"previewUrl":file,"sampleUrl":file,"fileUrl":file,"width":null,"height":null,"score":null,"rating":null,"md5":null,"createdAt":null,"tags":fa_tags(media.value().attr("data-tags")),"favCount":null,"uploader":null,"fileExt":null,"fileSize":null,"favorited":null,"voted":null,"parentId":null,"hasChildren":false,"poolIds":[],"title":text(".submission-title h2"),"description":text(".submission-description-text")}),
    )
}
fn gel_tags(html: &str) -> Result<Value> {
    let doc = Html::parse_document(html);
    let mut tags = Vec::new();
    for item in doc.select(&selector("li[class*='tag-type-']")) {
        let category = item
            .value()
            .classes()
            .find_map(|c| c.strip_prefix("tag-type-"))
            .unwrap_or("general");
        let category = if category == "metadata" {
            "meta"
        } else {
            category
        };
        let tag = item.select(&selector("a[href*='search=']")).find_map(|a| {
            let base = Url::parse("https://example.com").unwrap();
            let url = base.join(a.value().attr("href")?).ok()?;
            let (_, name) = url.query_pairs().find(|(k, _)| k == "search")?;
            Some(crate::tags::normalize(&name))
        });
        if let Some(tag) = tag {
            tags.push(json!({"tag":tag,"category":category}));
        }
    }
    if tags.is_empty() {
        return Err(booru_http::remote("The site did not expose tag categories. The listing's tags are still available; try again later."));
    }
    Ok(json!(tags))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_media_links_preserve_video_extension_and_bind_site_and_address() {
        let key = b"fake-test-key";
        let value = signed(
            key,
            "site-a",
            &json!("https://cdn.example.com/movie.webm?version=2"),
        );
        let path = value.as_str().unwrap();
        assert!(path.starts_with("/explore/media/file.webm?"));
        let url = Url::parse(&format!("http://localhost{path}")).unwrap();
        let q: HashMap<_, _> = url.query_pairs().collect();
        let signature = signature(key, "site-a", &q["u"]);
        assert_eq!(
            q["s"],
            signature
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let key = hmac::Key::new(hmac::HMAC_SHA256, key);
        assert!(hmac::verify(&key, format!("site-b\0{}", q["u"]).as_bytes(), &signature).is_err());
        assert!(hmac::verify(&key, b"site-a\0https://example.com/other", &signature).is_err());
    }
    #[test]
    fn furaffinity_and_gelbooru_html_keep_categories_and_reject_challenges() {
        let site = Site {
            id: "test".into(),
            name: "Test".into(),
            engine: "furaffinity".into(),
            base: "https://www.furaffinity.net".into(),
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let html="<img id='submissionImg' data-fullview-src='//d.furaffinity.net/file.gif?x=1&amp;y=2' data-tags='u_test_artist test_artist s_canine s_all c_digital'><div class='submission-title'><h2>Neutral &amp; Title</h2></div><section class='submission-description-text'><p>Hello <strong>world</strong></p></section>";
        let p = fa_submission(&site, "7", html).unwrap();
        assert_eq!(p["title"], "Neutral & Title");
        assert_eq!(p["fileUrl"], "https://d.furaffinity.net/file.gif?x=1&y=2");
        let tags = p["tags"].as_array().unwrap();
        assert_eq!(tags.iter().filter(|t| t["tag"] == "test_artist").count(), 1);
        assert_eq!(
            tags.iter().find(|t| t["tag"] == "test_artist").unwrap()["category"],
            "artist"
        );
        assert!(fa_listing(
            &site,
            "<main id='pageid-browse'>Just a moment cf-chl-</main>"
        )
        .is_err());
        assert!(fa_submission(
            &site,
            "7",
            "<img id='submissionImg' src='https://evil.example/file.png'>"
        )
        .is_err());
        let tags=gel_tags("<li class='tag-type-artist'><a href='/index.php?page=wiki&amp;s=view&amp;search=test_artist'>Wiki</a></li><li class='tag-type-metadata'><a href='/index.php?search=digital'>Wiki</a></li>").unwrap();
        assert_eq!(
            tags,
            json!([{"tag":"test_artist","category":"artist"},{"tag":"digital","category":"meta"}])
        );
    }
    #[test]
    fn a_site_that_answers_with_more_posts_than_asked_loses_none() {
        let ids = ["fa".to_owned(), "e621".to_owned()];
        let by_site = HashMap::from([
            (
                "fa".to_owned(),
                vec![json!("fa1"), json!("fa2"), json!("fa3")],
            ),
            ("e621".to_owned(), vec![json!("e1")]),
        ]);
        assert_eq!(
            alternate(&ids, &by_site),
            [json!("fa1"), json!("e1"), json!("fa2"), json!("fa3")]
        );
    }

    #[tokio::test]
    async fn remote_motion_preview_encodes_a_gif_and_rejects_other_media() {
        let temp = tempfile::tempdir().unwrap();
        let temp = temp.path().join("temp");
        let gif = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=15:duration=1",
                "-f",
                "gif",
                "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(gif.status.success());
        let (mime, bytes) = motion_preview(axum::http::Response::new(gif.stdout).into(), &temp)
            .await
            .unwrap();
        assert_eq!(mime, "video/webm");
        assert_eq!(&bytes[..4], &[0x1a, 0x45, 0xdf, 0xa3]);
        assert!(
            motion_preview(axum::http::Response::new("not a GIF").into(), &temp)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_kept_picture_stays_in_the_webview_like_a_streamed_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let fetched = kept(&db, "media:site-a:x", "image/png".into(), b"png".to_vec());
        let reread = picture("image/png".into(), b"png".to_vec().into());
        for response in [fetched, reread] {
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                SIGNED_MEDIA_CACHE
            );
        }
        // The picture is kept in the background; the folder must outlive that write.
        for _ in 0..100 {
            if cache::get(&db, "media:site-a:x").await.unwrap().is_some() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the picture was not kept");
    }

    #[tokio::test]
    async fn read_marks_are_batched_and_proxy_key_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let library = dir.path().join("library");
        let db = Database::open(&data, &library).unwrap();
        db.call(|c|{c.execute("INSERT INTO read_marks (scope,item_key,user_id,read_at) VALUES ('post','site-a:7','device-owner','now')",[])?;Ok(())}).await.unwrap();
        let key = media_key(&db).await.unwrap();
        let site = Site {
            id: "site-a".into(),
            name: "Test".into(),
            engine: "e621".into(),
            base: "https://e621.net".into(),
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let p = json!({"remoteId":"7","previewUrl":"https://cdn.example.com/a.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/a.webm","fileExt":"webm","favorited":null});
        let gif = json!({"remoteId":"9","previewUrl":"https://cdn.example.com/poster.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/loop.gif","fileExt":"gif"});
        let decorated = decorate(&db, &site, vec![p.clone(), gif], &key)
            .await
            .unwrap();
        let link = decorated[1]["motionThumbnailUrl"].as_str().unwrap();
        assert!(link.ends_with("&motion=1"));
        assert_eq!(
            verified_media(&key, link),
            Some(("site-a".into(), "https://cdn.example.com/loop.gif".into()))
        );
        assert_eq!(decorated[0]["read"], true);
        assert_eq!(decorated[0]["favoriteDeclined"], false);
        db.call(|c| crate::favorites::decline(c, "site-a", "7", true))
            .await
            .unwrap();
        let declined = decorate(&db, &site, vec![p], &key).await.unwrap();
        assert_eq!(declined[0]["favoriteDeclined"], true);
        // Previews go through the core, which keeps them; the video file streams from the CDN.
        assert_eq!(decorated[0]["fileUrl"], "https://cdn.example.com/a.webm");
        assert_eq!(
            verified_media(&key, decorated[0]["previewUrl"].as_str().unwrap()),
            Some(("site-a".into(), "https://cdn.example.com/a.jpg".into()))
        );
        assert!(decorated[0]["matchPreviewUrl"]
            .as_str()
            .unwrap()
            .starts_with("/explore/media/"));
        let furaffinity = Site {
            engine: "furaffinity".into(),
            ..site
        };
        let p = json!({"remoteId":"8","previewUrl":"https://cdn.example.com/b.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/b.png","fileExt":"png","favorited":null});
        let decorated = decorate(&db, &furaffinity, vec![p], &key).await.unwrap();
        assert!(decorated[0]["previewUrl"]
            .as_str()
            .unwrap()
            .starts_with("/explore/media/"));
        drop(db);
        let db = Database::open(&data, &library).unwrap();
        assert_eq!(media_key(&db).await.unwrap(), key);
    }
    #[tokio::test]
    async fn a_post_from_a_site_without_categories_takes_the_vocabulary_categories() {
        // Rule34 sends every tag as general; Subscriptions, Explore and History all show posts
        // through `decorate`, so an artist the vocabulary knows is an artist on each of them.
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        db.call(|c| {
            c.execute("INSERT INTO tag_categories (tag,category) VALUES ('known_artist','artist'),('fox','species')", [])?;
            Ok(())
        })
        .await
        .unwrap();
        let key = media_key(&db).await.unwrap();
        let site = Site {
            id: "rule34".into(),
            name: "Rule34".into(),
            engine: "gelbooru".into(),
            base: "https://api.rule34.xxx".into(),
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        let post = json!({"remoteId":"1","previewUrl":"https://cdn.example.com/a.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/a.png","fileExt":"png","favorited":null,
            "tags":[{"tag":"known_artist","category":"general"},{"tag":"Fox","category":"general"},{"tag":"unknown_tag","category":"general"},{"tag":"comic","category":"meta"}]});
        let decorated = decorate(&db, &site, vec![post], &key).await.unwrap();
        assert_eq!(
            decorated[0]["tags"],
            json!([{"tag":"known_artist","category":"artist"},{"tag":"Fox","category":"species"},{"tag":"unknown_tag","category":"general"},{"tag":"comic","category":"meta"}])
        );
    }
    #[test]
    fn a_post_with_a_parent_and_children_finds_both_generations() {
        assert_eq!(
            group_searches("e621", "5", "4", true),
            vec![vec!["~id:4", "~parent:4", "~parent:5"]]
        );
        assert_eq!(
            group_searches("e621", "5", "4", false),
            vec![vec!["~id:4", "~parent:4"]]
        );
        assert_eq!(
            group_searches("danbooru", "5", "4", true),
            vec![vec!["parent:4"], vec!["parent:5"]]
        );
    }
    #[test]
    fn pool_order_accepts_sparse_ids_and_rejects_invented_positions() {
        let p = pool(&json!({"id":3,"name":"neutral_set","post_ids":[7,3,12]})).unwrap();
        assert_eq!(p.ids, vec!["7", "3", "12"]);
        assert!(pool(&json!({"id":3,"name":"set","post_ids":["../secret"]})).is_err());
    }
}
