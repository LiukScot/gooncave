//! Reading the feed: one page, the progress and the count of new posts.

use super::*;

pub(super) async fn chosen_sites(
    db: &Database,
    wanted: &Option<HashSet<String>>,
) -> Result<Vec<Site>> {
    Ok(boorus::sites(db)
        .await?
        .into_iter()
        .filter(|s| s.enabled && wanted.as_ref().is_none_or(|ids| ids.contains(&s.id)))
        .collect())
}
pub(super) async fn feed(
    State(db): State<Database>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let q = feed_query(&q)?;
    let sites = chosen_sites(&db, &q.sites).await?;
    let t = Transport::default();
    let page = page(&db, &t, sites, q).await?;
    Ok(Json(page))
}
/// One feed page from the saved posts. The first page reads the searches never read before; when
/// the saved posts do not fill it, it syncs before it reads older pages. Once it has its posts it
/// starts a sync in the background; the posts it finds wait above (see [`new_posts`]).
pub(super) async fn page(
    db: &Database,
    t: &Transport,
    sites: Vec<Site>,
    q: FeedQuery,
) -> Result<Value> {
    let mut failed = HashMap::new();
    if q.cursor.is_none() {
        let pending = prepare(db, t, &sites).await?;
        let behind = pending
            .iter()
            .filter(|r| r.behind(&sites[r.site], now()))
            .collect::<Vec<_>>();
        if !behind.is_empty() {
            let mut waits = Vec::new();
            for row in &behind {
                let name = &sites[row.site].name;
                if !waits.iter().any(|(n, _)| n == name) {
                    let read = if row.unread() {
                        "never read".to_owned()
                    } else {
                        format!("last read {} min ago", (now() - row.synced_at) / 60)
                    };
                    waits.push((name.clone(), read));
                }
            }
            let waits = waits
                .iter()
                .map(|(name, read)| format!("{name} ({read})"))
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!(
                "[developer] Opening Subscriptions waits for {} searches of {waits}.",
                behind.len()
            );
            let _guard = db.subscription_feed.lock().await;
            failed = sync_sites(db, t, &sites, true).await;
        }
    }
    let key = q.cursor.clone().unwrap_or_else(Key::top);
    let deadline = Instant::now() + READ_BUDGET;
    // The opening syncs before it reads older pages: new posts come above them.
    let mut synced = q.cursor.is_some();
    let (posts, floor) = loop {
        let ok = sites
            .iter()
            .enumerate()
            .filter(|(i, _)| !failed.contains_key(i))
            .map(|(_, s)| s.clone())
            .collect::<Vec<_>>();
        if ok.is_empty() {
            break (vec![], None);
        }
        let (ids, key, limit, unread) = (
            ok.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            key.clone(),
            q.limit,
            q.unread,
        );
        let (posts, floor) = db
            .call(move |c| saved_page(c, &ids, &key, limit, unread))
            .await?;
        if posts.len() >= q.limit {
            break (posts, floor);
        }
        if !synced {
            synced = true;
            let _guard = db.subscription_feed.lock().await;
            for (site, error) in sync_sites(db, t, &sites, false).await {
                eprintln!(
                    "[developer] The subscriptions of {} did not sync: {error}",
                    sites[site].name
                );
            }
            continue;
        }
        if floor.is_none() || Instant::now() >= deadline {
            break (posts, floor);
        }
        // Not a page yet: read the searches whose oldest saved post is the newest.
        let held = sites.clone();
        let open = db.call(move |c| open_searches(c, &held)).await?;
        let mut per_site = HashMap::<usize, usize>::new();
        let batch = open
            .into_iter()
            .filter(|r| !failed.contains_key(&r.site))
            .filter(|r| {
                let n = per_site.entry(r.site).or_default();
                *n += 1;
                *n <= subs::parallel_searches(&sites[r.site])
            })
            .take(subs::PARALLEL_SEARCHES)
            .collect::<Vec<_>>();
        let reported = report_older(db, site_names(&sites, &batch));
        let (saved, errors) = run(db, t, &sites, batch, older_job, false).await;
        drop(reported);
        hits(db, &sites, &saved).await;
        failed.extend(errors);
    };
    if q.cursor.is_none() {
        // After the page's own reading: the sync would compete with it for the same sites.
        let (db, t) = (db.clone(), t.clone());
        tokio::spawn(async move { sync(&db, &t, false).await });
    }
    let has_more = posts.len() > q.limit || floor.is_some();
    let posts = posts.into_iter().take(q.limit).collect::<Vec<_>>();
    let next = posts.last().map(|(k, _)| k.clone()).unwrap_or(key);
    let newest = match posts.first() {
        Some((k, _)) => Some(k.at),
        // An empty feed still counts what a sync saves after it.
        None if q.cursor.is_none() && !sites.is_empty() => {
            let ids = sites.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
            Some(
                db.call(move |c| {
                    Ok(c.query_row(
                        &format!(
                            "SELECT coalesce(max(sort_at), 0) FROM subscription_posts
                             WHERE site_id IN ({})",
                            placeholders(ids.len())
                        ),
                        params_from_iter(&ids),
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .await?,
            )
        }
        None => None,
    };
    let media = explore::media_key(db).await?;
    let mut grouped = HashMap::<String, Vec<Value>>::new();
    for (k, post) in &posts {
        grouped
            .entry(k.site.clone())
            .or_default()
            .push(post.clone());
    }
    let mut decorated = HashMap::new();
    for site in &sites {
        if let Some(list) = grouped.remove(&site.id) {
            for post in explore::decorate(db, site, list, &media).await? {
                let id = post["remoteId"].as_str().unwrap_or_default().to_owned();
                decorated.insert((site.id.clone(), id), post);
            }
        }
    }
    let shown = posts
        .into_iter()
        .filter_map(|(k, _)| decorated.remove(&(k.site, k.id)))
        .collect::<Vec<_>>();
    let errors = failed
        .into_iter()
        .map(|(i, e)| crate::booru_http::site_error(&sites[i].id, &sites[i].name, &e))
        .collect::<Vec<_>>();
    Ok(json!({
        "posts": shown,
        "hasMore": has_more,
        "nextCursor": has_more.then(|| next.encode()),
        "newestAt": newest,
        "siteErrors": errors,
    }))
}
/// The searches the running sync has read and has to read, `read` and `total`, and the names of
/// the sites it reads, `sites`; all null when no sync runs. A failed site's searches never count
/// as read. `total` is 0 while a feed page reads older posts of `sites`, which it does not count.
/// `slowSites` take over twice their usual time; `slowConnection` says every site measured does,
/// two at least, so the network rather than one site is slow.
pub(super) async fn progress(State(db): State<Database>) -> Json<Value> {
    let progress = db
        .subscription_progress
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    Json(match progress {
        Some(p) => json!({
            "read": p.read,
            "total": p.total,
            "sites": p.sites,
            "slowSites": p.slow,
            "slowConnection": p.measured.len() >= 2 && p.slow.len() == p.measured.len(),
        }),
        None => {
            json!({"read": null, "total": null, "sites": null, "slowSites": [], "slowConnection": false})
        }
    })
}
/// How many saved posts are newer than `after` (a feed's `newestAt`): what a sync found while
/// the feed was open.
pub(super) async fn new_posts(
    State(db): State<Database>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let after = q
        .get("after")
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or_else(|| Error::Invalid("Supply after as seconds since 1970.".into()))?;
    let options = feed_query(&q)?;
    let ids = chosen_sites(&db, &options.sites)
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect::<Vec<_>>();
    let count = db
        .call(move |c| {
            if ids.is_empty() {
                return Ok(0);
            }
            let unread = if options.unread {
                "AND NOT EXISTS(SELECT 1 FROM read_marks m WHERE m.scope='post' AND m.user_id=?
                    AND m.item_key=p.site_id||':'||p.remote_id)"
            } else {
                ""
            };
            let mut args: Vec<rusqlite::types::Value> =
                ids.iter().cloned().map(Into::into).collect();
            args.push(after.into());
            if options.unread {
                args.push(OWNER_ID.to_owned().into());
            }
            Ok(c.query_row(
                &format!(
                    "SELECT count(*) FROM subscription_posts p
                     WHERE site_id IN ({}) AND sort_at>? {unread}",
                    placeholders(ids.len())
                ),
                params_from_iter(args),
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await?;
    Ok(Json(json!({ "count": count })))
}

/// Keeps a saved post's favorite as the person set it, until the next sync reads it again.
pub(crate) async fn set_favorited(
    db: &Database,
    site: &str,
    id: &str,
    favorited: bool,
) -> Result<()> {
    let (site, id) = (site.to_owned(), id.to_owned());
    db.call(move |c| {
        c.execute(
            "UPDATE subscription_posts SET post=json_set(post,'$.favorited',json(?3))
             WHERE site_id=?1 AND remote_id=?2",
            params![site, id, if favorited { "true" } else { "false" }],
        )?;
        Ok(())
    })
    .await
}
