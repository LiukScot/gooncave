//! Explore's search, post, tag, text, comment and relation routes.

use super::*;

pub(super) async fn search(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Json<Value>> {
    let s = options(&q)?;
    let sites = searched_sites(&db, &q, &s).await?;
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
/// The enabled sites of `q`'s `sites` (all when absent) that can run `s`.
async fn searched_sites(db: &Database, q: &QueryMap, s: &Search) -> Result<Vec<Site>> {
    let wanted = query_text(q, "sites", 2000)?.map(|v| {
        v.split(|c: char| c == ',' || c.is_whitespace())
            .collect::<HashSet<_>>()
    });
    Ok(boorus::sites(db)
        .await?
        .into_iter()
        .filter(|site| {
            site.enabled
                && wanted.as_ref().is_none_or(|w| w.contains(site.id.as_str()))
                && (!matches!(site.engine.as_str(), "furaffinity" | "shimmie") || s.sort == "new")
                && (site.engine != "furaffinity" || s.tags.is_empty())
        })
        .collect())
}
/// How many posts the search finds on each site it runs on: a number, or null where the site
/// gives none or could not answer. Asked beside the first page, so it never delays it.
pub(super) async fn totals(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Json<Value>> {
    let s = options(&q)?;
    let mut jobs = JoinSet::new();
    let slots = Arc::new(Semaphore::new(4));
    for site in searched_sites(&db, &q, &s).await? {
        let (s, slots, db) = (s.clone(), slots.clone(), db.clone());
        jobs.spawn(async move {
            let _slot = slots.acquire().await.expect("owned semaphore");
            let key = format!("total:{}:{s:?}", site.id);
            let (t, held) = (Transport::default(), site.clone());
            let found = cache::remember(
                &db,
                &key,
                Keep::Revalidate(cache::HOUR),
                move || async move { Ok(json!(booru_engines::total(&t, &held, &s).await?)) },
            )
            .await;
            (site, found)
        });
    }
    let mut totals = serde_json::Map::new();
    while let Some(job) = jobs.join_next().await {
        let (site, found) =
            job.map_err(|_| booru_http::remote("The count was interrupted. Try again."))?;
        let total = found.unwrap_or_else(|e| {
            eprintln!("[developer] {} could not count the search: {e}", site.name);
            Value::Null
        });
        totals.insert(site.id, total);
    }
    Ok(Json(json!({ "totals": totals })))
}
pub(super) async fn single(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
    let id = remote_id(&q, "remoteId")?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let Some(post) = cached_post(&db, &Transport::default(), &site, &id, Keep::Fallback).await?
    else {
        return Ok(crate::files::not_found("Post"));
    };
    let key = media_key(&db).await?;
    let post = decorate(&db, &site, vec![post], &key).await?.remove(0);
    Ok(Json(json!({"post":post})).into_response())
}
pub(super) async fn post_tags(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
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

pub(super) async fn post_text(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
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
pub(super) async fn post_comments(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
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
pub(super) async fn relations(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
) -> Result<Response> {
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
