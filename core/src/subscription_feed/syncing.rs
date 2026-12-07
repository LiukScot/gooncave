//! Syncing each followed search: preparing rows, saving posts and reading older pages.

use super::*;

/// Brings the saved searches of `sites` in line with the subscriptions and returns them. A site
/// whose subscriptions changed starts again from its newest posts.
pub(super) async fn prepare(db: &Database, t: &Transport, sites: &[Site]) -> Result<Vec<Row>> {
    let (tags, artists, pools) = db
        .call(|c| Ok((store::searches(c)?, store::artists(c)?, store::pools(c)?)))
        .await?;
    let mut plans = Vec::new();
    for site in sites {
        let searches = subs::site_searches(&tags, &artists, &pools, site);
        let absent = subs::absent_searches(db, t, site, &searches).await;
        let queries = subs::site_queries(&searches, &absent, site);
        // The inbox does not depend on the searches.
        let searches = if site.engine == "furaffinity" {
            vec![]
        } else {
            searches
        };
        let of = json!({"engine": site.engine, "base": site.base, "searches": searches});
        plans.push((site.id.clone(), of, queries));
    }
    let followed = json!(artists).to_string();
    db.call(move |c| {
        let tx = c.transaction()?;
        let mut rows = Vec::new();
        for (index, (site, of, queries)) in plans.into_iter().enumerate() {
            let inbox = of["engine"] == "furaffinity";
            let saved: Option<String> = tx
                .query_row(
                    "SELECT searches FROM subscription_sites WHERE site_id=?1",
                    [&site],
                    |r| r.get(0),
                )
                .optional()?;
            let saved = saved.and_then(|s| serde_json::from_str::<Value>(&s).ok());
            if saved.as_ref() != Some(&of) {
                if !keeps_posts(saved.as_ref(), &of) {
                    tx.execute("DELETE FROM subscription_posts WHERE site_id=?1", [&site])?;
                    tx.execute(
                        "DELETE FROM subscription_searches WHERE site_id=?1",
                        [&site],
                    )?;
                }
                let of = of.to_string();
                tx.execute(
                    "INSERT INTO subscription_sites(site_id,searches) VALUES (?1,?2)
                     ON CONFLICT(site_id) DO UPDATE SET searches=excluded.searches",
                    params![site, of],
                )?;
            }
            // The inbox has no searches to compare, so an artist unfollowed here or on the site
            // takes their posts along. Only once the watchlist has been read: before, no one is
            // followed yet.
            if inbox && store::seen_artists(&tx, &site)?.is_some() {
                tx.execute(
                    "DELETE FROM subscription_posts WHERE site_id=?1
                       AND lower(json_extract(post,'$.uploader')) NOT IN (SELECT value FROM json_each(?2))",
                    params![site, followed],
                )?;
            }
            // Searches regrouped (a Danbooru tag got its first post) keep the posts read so far.
            let keys = queries.iter().map(|q| query_key(q)).collect::<HashSet<_>>();
            let mut stale = Vec::new();
            {
                let mut s =
                    tx.prepare("SELECT query FROM subscription_searches WHERE site_id=?1")?;
                for key in s.query_map([&site], |r| r.get::<_, String>(0))? {
                    let key = key?;
                    if !keys.contains(&key) {
                        stale.push(key);
                    }
                }
            }
            for key in stale {
                tx.execute(
                    "DELETE FROM subscription_searches WHERE site_id=?1 AND query=?2",
                    params![site, key],
                )?;
            }
            for query in queries {
                let key = query_key(&query);
                tx.execute(
                    "INSERT OR IGNORE INTO subscription_searches(site_id,query) VALUES (?1,?2)",
                    params![site, key],
                )?;
                let (head, tail, tail_at, synced_at): (String, String, Option<i64>, i64) = tx
                    .query_row(
                        "SELECT head,tail,tail_at,synced_at FROM subscription_searches
                         WHERE site_id=?1 AND query=?2",
                        params![site, key],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )?;
                rows.push(Row {
                    site: index,
                    query,
                    head: serde_json::from_str(&head).map_err(|_| damaged())?,
                    tail: serde_json::from_str(&tail).map_err(|_| damaged())?,
                    tail_at,
                    synced_at,
                });
            }
        }
        tx.commit()?;
        Ok(rows)
    })
    .await
}

/// Whether a site's saved posts still belong to the feed after its searches changed from `saved`
/// to `now`: they do when the site is the same and every search followed before still is. Posts
/// do not record the search that found them, so a removed search clears the site's posts.
pub(super) fn keeps_posts(saved: Option<&Value>, now: &Value) -> bool {
    let Some(saved) = saved else {
        return false;
    };
    let searches = |v: &Value| v["searches"].as_array().cloned().unwrap_or_default();
    let followed = searches(now);
    saved["engine"] == now["engine"]
        && saved["base"] == now["base"]
        && searches(saved).iter().all(|s| followed.contains(s))
}

/// Each post's sort date: its own, never later than the post above it (see
/// [`subs::run_dates`]); a page without dates takes the time it was read.
pub(super) fn dated(posts: Vec<Value>, above: Option<i64>) -> Vec<(i64, Value)> {
    let at = now();
    let dates = subs::run_dates(&posts, above);
    posts
        .into_iter()
        .zip(dates)
        .map(|(mut post, date)| {
            let date = if date == i64::MAX { at } else { date };
            // Shown with the date it sorts by, so it never reads newer than a post above it.
            if subs::posted(&post).is_none_or(|d| d > date) {
                if let Some(text) = time::OffsetDateTime::from_unix_timestamp(date)
                    .ok()
                    .and_then(|d| {
                        d.format(&time::format_description::well_known::Rfc3339)
                            .ok()
                    })
                {
                    post["createdAt"] = json!(text);
                }
            }
            (date, post)
        })
        .collect()
}
/// A post read again (by a second search, or a later sync) keeps its place and the date shown
/// with it; the rest of it is updated.
pub(super) fn save_posts(c: &Connection, site: &str, posts: &[(i64, Value)]) -> Result<()> {
    let mut s = c.prepare(
        "INSERT INTO subscription_posts(site_id,remote_id,sort_at,post) VALUES (?1,?2,?3,?4)
         ON CONFLICT(site_id,remote_id) DO UPDATE
         SET post=json_set(excluded.post,'$.createdAt',json_extract(post,'$.createdAt'))",
    )?;
    for (date, post) in posts {
        let id = post["remoteId"]
            .as_str()
            .ok_or_else(|| crate::booru_http::remote("The site sent a post without an ID."))?;
        s.execute(params![site, id, date, post.to_string()])?;
    }
    Ok(())
}

/// Reads the posts of `row` newer than the newest saved, or its first page when it has none.
/// Returns the posts saved.
pub(super) async fn sync_row(
    db: &Database,
    t: &Transport,
    site: &Site,
    row: &Row,
) -> Result<Vec<Value>> {
    let first = row.unread();
    let known = row.head.iter().map(String::as_str).collect::<HashSet<_>>();
    let newest_known = row
        .head
        .iter()
        .filter_map(|id| id.parse::<u64>().ok())
        .max();
    let mut at = Position::default();
    let mut found = Vec::new();
    let mut reached = first;
    for _ in 0..if first { 1 } else { MAX_NEW_PAGES } {
        let read = subs::read(t, site, &row.query, &at).await?;
        let mut stop = false;
        for post in &read.posts {
            let id = post["remoteId"].as_str().unwrap_or_default();
            if known.contains(id)
                || subs::post_id(post)
                    .zip(newest_known)
                    .is_some_and(|(n, m)| n <= m)
            {
                stop = true;
                break;
            }
            found.push(post.clone());
        }
        at = read.after(&at);
        if stop || at.done {
            reached = true;
            break;
        }
    }
    let posts = dated(found, None);
    let mut head = posts
        .iter()
        .filter_map(|(_, p)| p["remoteId"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    head.extend(row.head.iter().cloned());
    head.truncate(HEAD_IDS);
    let oldest = posts.last().map(|(date, _)| *date);
    let (site_id, key, saved) = (site.id.clone(), query_key(&row.query), posts.clone());
    let kept = db
        .call(move |c| {
            let tx = c.transaction()?;
            if !followed(&tx, &site_id, &key)? {
                return Ok(false);
            }
            save_posts(&tx, &site_id, &saved)?;
            tx.execute(
            "UPDATE subscription_searches SET head=?3, synced_at=?4 WHERE site_id=?1 AND query=?2",
            params![site_id, key, json!(head).to_string(), now()],
        )?;
            if !reached || first {
                // A first read, or more new posts than one sync reads: older posts carry on from here.
                tx.execute(
                    "UPDATE subscription_searches SET tail=?3, tail_at=?4, done=?5
                 WHERE site_id=?1 AND query=?2",
                    params![
                        site_id,
                        key,
                        serde_json::to_string(&at).map_err(|e| Error::Storage(e.to_string()))?,
                        oldest.unwrap_or_else(now),
                        at.done
                    ],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
        .await?;
    Ok(saved_posts(kept, posts))
}

/// Whether `key` is still one of the site's searches. `prepare` drops a search whose
/// subscription was removed, with its posts, while a sync may still be reading it.
pub(super) fn followed(c: &Connection, site: &str, key: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM subscription_searches WHERE site_id=?1 AND query=?2)",
        params![site, key],
        |r| r.get(0),
    )?)
}
pub(super) fn saved_posts(kept: bool, posts: Vec<(i64, Value)>) -> Vec<Value> {
    if kept {
        posts.into_iter().map(|(_, p)| p).collect()
    } else {
        Vec::new()
    }
}

/// Reads the next older page of `row`. Returns the posts saved.
pub(super) async fn read_older(
    db: &Database,
    t: &Transport,
    site: &Site,
    row: &Row,
) -> Result<Vec<Value>> {
    let read = subs::read(t, site, &row.query, &row.tail).await?;
    let next = read.after(&row.tail);
    let posts = dated(read.posts, row.tail_at);
    let oldest = posts.last().map(|(date, _)| *date).or(row.tail_at);
    let (site_id, key, saved) = (site.id.clone(), query_key(&row.query), posts.clone());
    let (from, to) = (
        serde_json::to_string(&row.tail).map_err(|e| Error::Storage(e.to_string()))?,
        serde_json::to_string(&next).map_err(|e| Error::Storage(e.to_string()))?,
    );
    let kept = db
        .call(move |c| {
            let tx = c.transaction()?;
            if !followed(&tx, &site_id, &key)? {
                return Ok(false);
            }
            // A sync that moved the tail meanwhile wins; these posts are saved either way.
            save_posts(&tx, &site_id, &saved)?;
            tx.execute(
                "UPDATE subscription_searches SET tail=?4, tail_at=?5, done=?6
             WHERE site_id=?1 AND query=?2 AND tail=?3",
                params![site_id, key, from, to, oldest, next.done],
            )?;
            tx.commit()?;
            Ok(true)
        })
        .await?;
    Ok(saved_posts(kept, posts))
}

pub(super) type Work =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<Value>>> + Send>>;
pub(super) type Job = fn(Database, Transport, Site, Row) -> Work;
pub(super) fn sync_job(db: Database, t: Transport, site: Site, row: Row) -> Work {
    Box::pin(async move { sync_row(&db, &t, &site, &row).await })
}
pub(super) fn older_job(db: Database, t: Transport, site: Site, row: Row) -> Work {
    Box::pin(async move { read_older(&db, &t, &site, &row).await })
}

/// Runs `job` on each row, a few at a time per site. Returns the posts saved, by site index, and
/// the first error of each site that failed. With `count`, each finished row counts in
/// `subscription_progress`, which also hears of the sites slower than usual (see [`usual_times`]).
/// A site whose searches took long is logged with its slowest one, so a report says which site
/// held "Reading your searches" up.
pub(super) async fn run(
    db: &Database,
    t: &Transport,
    sites: &[Site],
    rows: Vec<Row>,
    job: Job,
    count: bool,
) -> (Vec<(usize, Value)>, HashMap<usize, String>) {
    let mut queued = rows.into_iter().collect::<std::collections::VecDeque<_>>();
    let mut running = vec![0; sites.len()];
    let started = tokio::time::Instant::now();
    let usual = usual_times(db, sites).await;
    // How long each search took, by site index.
    let mut timing = vec![Vec::<Duration>::new(); sites.len()];
    let mut pending = tokio::task::JoinSet::new();
    let (mut saved, mut failed) = (Vec::new(), HashMap::new());
    // The iPhone freezes the app in the background, and a search it froze took hours.
    let mut frozen = false;
    loop {
        while pending.len() < subs::PARALLEL_SEARCHES {
            let Some(at) = queued
                .iter()
                .position(|r| running[r.site] < subs::parallel_searches(&sites[r.site]))
            else {
                break;
            };
            let row = queued.remove(at).unwrap();
            running[row.site] += 1;
            let index = row.site;
            let work = job(db.clone(), t.clone(), sites[index].clone(), row);
            pending.spawn(async move {
                let began = tokio::time::Instant::now();
                let result = work.await;
                (index, began.elapsed(), result)
            });
        }
        let done = loop {
            let woke = tokio::time::Instant::now();
            let done = tokio::select! {
                done = pending.join_next() => Some(done),
                () = tokio::time::sleep(AWAKE_TICK) => None,
            };
            if woke.elapsed() > FROZEN_AFTER {
                frozen = true;
            }
            if let Some(done) = done {
                break done;
            }
        };
        let Some(done) = done else {
            break;
        };
        match done {
            Ok((index, took, result)) => {
                running[index] -= 1;
                timing[index].push(took);
                if let Some(progress) = db
                    .subscription_progress
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .as_mut()
                {
                    if count {
                        progress.read += 1;
                    }
                    if frozen {
                        progress.slow.clear();
                    } else if let Some(usual) = usual[index] {
                        let slow = median(&timing[index]) > usual * SLOWER_THAN_USUAL;
                        mark(progress, &sites[index].name, slow);
                    }
                }
                match result {
                    Ok(posts) => saved.extend(posts.into_iter().map(|p| (index, p))),
                    Err(e) => {
                        failed.entry(index).or_insert_with(|| e.to_string());
                        // The other searches of a failing site would fail the same way.
                        queued.retain(|r| r.site != index);
                    }
                }
            }
            // A task that panicked keeps its slot: its site has failed anyway.
            Err(e) => eprintln!("[developer] A subscription search task failed: {e}"),
        }
    }
    let took = started.elapsed();
    if took >= SLOW_RUN {
        for (site, times) in sites.iter().zip(&timing).filter(|(_, t)| !t.is_empty()) {
            eprintln!(
                "[developer] Subscriptions read {} searches of {} in a run of {:.1} s{}; the slowest took {:.1} s, {}.",
                times.len(),
                site.name,
                took.as_secs_f64(),
                if frozen { " that the iPhone froze in the background" } else { "" },
                times.iter().max().unwrap_or(&Duration::ZERO).as_secs_f64(),
                match usual[sites.iter().position(|s| s.id == site.id).unwrap_or(0)] {
                    Some(usual) => format!("half took under {:.1} s, usually {:.1} s", median(times).as_secs_f64(), usual.as_secs_f64()),
                    None => format!("half took under {:.1} s", median(times).as_secs_f64()),
                }
            );
        }
    }
    if !frozen {
        learn_usual_times(db, sites, &usual, &timing).await;
    }
    (saved, failed)
}

/// A running run wakes at least this often.
const AWAKE_TICK: Duration = Duration::from_secs(1);
/// A wake this long after the last one means the process was not running: the times of the run
/// measure the freeze, not the sites.
const FROZEN_AFTER: Duration = Duration::from_secs(10);
/// A run of searches this long is logged by site.
const SLOW_RUN: Duration = Duration::from_secs(5);
/// A site whose searches take this many times their usual time is slow.
const SLOWER_THAN_USUAL: u32 = 2;
/// How much one run moves a site's usual time: a fifth, so one slow run does not make slow usual.
const USUAL_WEIGHT: u32 = 5;

/// Adds `site` to the sites measured, and to the slow ones or out of them.
fn mark(progress: &mut SyncProgress, site: &str, slow: bool) {
    if !progress.measured.iter().any(|s| s == site) {
        progress.measured.push(site.to_owned());
    }
    progress.slow.retain(|s| s != site);
    if slow {
        progress.slow.push(site.to_owned());
    }
}
fn median(times: &[Duration]) -> Duration {
    let mut sorted = times.to_vec();
    sorted.sort();
    sorted.get(sorted.len() / 2).copied().unwrap_or_default()
}
/// How long one search of each site usually takes on this device, by site index: the reference
/// that tells a slow site or connection from a normal one. None for a site never measured, or
/// when it cannot be read, which only costs the warning.
async fn usual_times(db: &Database, sites: &[Site]) -> Vec<Option<Duration>> {
    let ids = sites.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    let read = db
        .call(move |c| {
            let mut s = c.prepare("SELECT usual_ms FROM subscription_sites WHERE site_id=?1")?;
            ids.iter()
                .map(|id| {
                    Ok(s.query_row([id], |r| r.get::<_, Option<i64>>(0))
                        .optional()?
                        .flatten())
                })
                .collect::<Result<Vec<_>>>()
        })
        .await;
    match read {
        Ok(times) => times
            .into_iter()
            .map(|ms| ms.map(|ms| Duration::from_millis(ms.max(0) as u64)))
            .collect(),
        Err(e) => {
            eprintln!("[developer] The usual time of the subscription sites was not read: {e}");
            vec![None; sites.len()]
        }
    }
}
/// Moves each site's usual time towards the middle time of its searches in this run.
async fn learn_usual_times(
    db: &Database,
    sites: &[Site],
    usual: &[Option<Duration>],
    timing: &[Vec<Duration>],
) {
    let learned = sites
        .iter()
        .zip(usual)
        .zip(timing)
        .filter(|(_, times)| !times.is_empty())
        .map(|((site, usual), times)| {
            let now = median(times);
            let next = usual.map_or(now, |u| (u * (USUAL_WEIGHT - 1) + now) / USUAL_WEIGHT);
            (site.id.clone(), next.as_millis() as i64)
        })
        .collect::<Vec<_>>();
    if learned.is_empty() {
        return;
    }
    let saved = db
        .call(move |c| {
            for (site, ms) in &learned {
                c.execute(
                    "UPDATE subscription_sites SET usual_ms=?2 WHERE site_id=?1",
                    params![site, ms],
                )?;
            }
            Ok(())
        })
        .await;
    if let Err(e) = saved {
        eprintln!("[developer] The usual time of the subscription sites was not saved: {e}");
    }
}
