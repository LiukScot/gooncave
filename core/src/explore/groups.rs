//! Post groups and pools: the posts around a post, for Explore and the file detail.

use super::*;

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
        // The site's answer above may be a day old: a favorite made or removed here since wins.
        if p["favoriteDeclined"] == true {
            p["favorited"] = json!(false);
        } else if !p["libraryFileId"].is_null() {
            p["favorited"] = json!(true);
        }
    }
    Ok(posts)
}
/// The site's posts of one group, undecorated, the parent first; empty under two posts.
pub(super) async fn group_posts(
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
pub(super) fn group_searches(
    engine: &str,
    id: &str,
    root: &str,
    own_children: bool,
) -> Vec<Vec<String>> {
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
pub(super) struct Pool {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) ids: Vec<String>,
}
pub(super) fn pool(v: &Value) -> Result<Pool> {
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
pub(super) async fn read_pool(t: &Transport, site: &Site, id: &str) -> Result<Pool> {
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
pub(super) async fn post_pools(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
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
pub(super) async fn pool_page(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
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
