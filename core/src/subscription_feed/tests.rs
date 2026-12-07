use super::*;
use crate::db::write_setting;
use axum::{extract::Request, response::IntoResponse, routing::any};
use std::sync::{Arc, Mutex};

type Posts = Arc<Mutex<Vec<(u64, &'static str, i64)>>>;

fn t() -> Transport {
    Transport {
        allow_loopback: true,
    }
}
/// An e621 that holds `posts` as (id, tag, unix seconds) and answers `~a ~b` (any of),
/// `a b` (all of), `page=N` and `page=b<id>` as e621 does, newest ID first.
async fn booru(posts: Posts) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let app = Router::new().fallback(any(move |request: Request| {
            let (requests, posts) = (captured.clone(), posts.clone());
            async move {
                let query = request.uri().query().unwrap_or("").to_owned();
                let url = reqwest::Url::parse(&format!("https://fixture.example/?{query}")).unwrap();
                let params = url.query_pairs().into_owned().collect::<HashMap<_, _>>();
                requests.lock().unwrap().push(format!("{} page={}", params["tags"], params["page"]));
                let terms = params["tags"].split(' ').collect::<Vec<_>>();
                let any = terms.iter().filter_map(|t| t.strip_prefix('~')).collect::<Vec<_>>();
                let all = terms.iter().filter(|t| !t.starts_with('~') && !t.contains(':')).collect::<Vec<_>>();
                let limit: usize = params["limit"].parse().unwrap();
                let mut rows = posts.lock().unwrap().iter()
                    .filter(|(_, tag, _)| all.iter().all(|t| *t == tag) && (any.is_empty() || any.contains(tag)))
                    .cloned()
                    .collect::<Vec<_>>();
                rows.sort_by_key(|p| std::cmp::Reverse(p.0));
                let rows = match params["page"].strip_prefix('b') {
                    Some(below) => {
                        let below: u64 = below.parse().unwrap();
                        rows.into_iter().filter(|p| p.0 < below).take(limit).collect::<Vec<_>>()
                    }
                    None => {
                        let page: usize = params["page"].parse().unwrap();
                        rows.into_iter().skip((page - 1) * limit).take(limit).collect()
                    }
                };
                let rows = rows.iter().map(|(id, tag, at)| {
                    let at = time::OffsetDateTime::from_unix_timestamp(*at).unwrap()
                        .format(&time::format_description::well_known::Rfc3339).unwrap();
                    json!({"id":id,"file":{"url":"https://cdn.example.com/post.jpg","ext":"jpg"},
                        "preview":{"url":"https://cdn.example.com/preview.jpg"},"tags":{"general":[tag]},
                        "created_at":at,"relationships":{},"pools":[]})
                }).collect::<Vec<_>>();
                Json(json!({"posts":rows})).into_response()
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, requests, task)
}
/// A site `fixture` of `engine` at `base`, saved with that address so a background sync
/// sees the same searches.
async fn setup(db: &Database, engine: &str, base: &str) -> Site {
    let (engine, base) = (engine.to_owned(), base.to_owned());
    db.call(move |c| {
            c.execute("INSERT INTO user_booru_sites(id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at)
                VALUES ('fixture',?1,'Fixture',?2,?3,0,1,0,'2026-10-12','2026-10-12')",params![OWNER_ID, engine, base])?;Ok(())
        }).await.unwrap();
    let mut site = boorus::site(db, "fixture".into()).await.unwrap().unwrap();
    site.base = base_of(db).await;
    site
}
async fn base_of(db: &Database) -> String {
    db.call(|c| {
        Ok(c.query_row(
            "SELECT base_url FROM user_booru_sites WHERE id='fixture'",
            [],
            |r| r.get::<_, String>(0),
        )?)
    })
    .await
    .unwrap()
}
async fn subscribe(db: &Database, tags: Value) {
    db.call(move |c| write_setting(c, "subscriptions.tags", &tags))
        .await
        .unwrap();
}
fn options(cursor: Option<Key>, limit: usize, unread: bool) -> FeedQuery {
    FeedQuery {
        limit,
        cursor,
        sites: None,
        unread,
    }
}
/// Reads the whole feed of `sites` `limit` posts at a time, as Show more does: the ids shown
/// and the site errors.
async fn read_feed(
    db: &Database,
    sites: &[Site],
    limit: usize,
    unread: bool,
) -> (Vec<String>, Vec<Value>) {
    let (mut ids, mut errors, mut cursor) = (vec![], vec![], None);
    for _ in 0..200 {
        let page = page(db, &t(), sites.to_vec(), options(cursor, limit, unread))
            .await
            .unwrap();
        ids.extend(
            page["posts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["remoteId"].as_str().unwrap().to_owned()),
        );
        errors.extend(page["siteErrors"].as_array().unwrap().iter().cloned());
        let Some(next) = page["nextCursor"].as_str() else {
            return (ids, errors);
        };
        cursor = Some(Key::decode(next).unwrap());
    }
    panic!("the feed never ended");
}
fn ids(range: impl DoubleEndedIterator<Item = u64>) -> Vec<String> {
    range.rev().map(|id| id.to_string()).collect()
}
fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    (dir, db)
}

#[tokio::test]
async fn every_post_of_a_search_comes_once_in_order_even_past_its_first_page() {
    let posts = (1..=100)
        .map(|id| {
            (
                id,
                if id % 2 == 0 { "fox" } else { "wolf" },
                1_800_000_000 + id as i64 * 60,
            )
        })
        .collect();
    let (base, requests, task) = booru(Arc::new(Mutex::new(posts))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox", "wolf"])).await;
    let (shown, errors) = read_feed(&db, &[site], 30, false).await;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(shown, ids(1..=100));
    // One search, `~fox ~wolf`, paged by ID: posts added on top cannot shift the next page.
    assert!(requests
        .lock()
        .unwrap()
        .iter()
        .all(|r| r.starts_with("~fox ~wolf page=")));
    task.abort();
}
#[tokio::test]
async fn searches_merge_by_date_and_an_older_post_never_follows_a_newer_one_later() {
    // `fox score:>10` is searched alone: two searches, one busy and recent, one sparse.
    let mut posts = (101..=160)
        .map(|id| (id, "fox", 1_800_000_000 + id as i64 * 60))
        .collect::<Vec<_>>();
    posts.extend((1..=30).map(|id| (id, "wolf", 1_800_000_000 + id as i64 * 400)));
    let (base, _, task) = booru(Arc::new(Mutex::new(posts.clone()))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox score:>10", "wolf"])).await;
    let (shown, _) = read_feed(&db, &[site], 25, false).await;
    posts.sort_by_key(|p| std::cmp::Reverse(p.2));
    assert_eq!(
        shown,
        posts.iter().map(|p| p.0.to_string()).collect::<Vec<_>>()
    );
    task.abort();
}
#[tokio::test]
async fn a_sync_saves_every_new_post_and_they_wait_above_an_open_feed() {
    // #710: a refresh that read only the newest page left the rest to land inside older days.
    let at = 1_800_000_000;
    let posts: Posts = Arc::new(Mutex::new(
        (1..=50).map(|id| (id, "fox", at + id as i64)).collect(),
    ));
    let (base, requests, task) = booru(posts.clone()).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    let first = page(&db, &t(), vec![site.clone()], options(None, 10, false))
        .await
        .unwrap();
    let newest = first["newestAt"].as_i64().unwrap();
    let cursor = Key::decode(first["nextCursor"].as_str().unwrap()).unwrap();
    // 100 posts arrive, more than two pages.
    posts
        .lock()
        .unwrap()
        .extend((51..=150).map(|id| (id, "fox", at + id as i64)));
    let _guard = db.subscription_feed.lock().await;
    db.call(|c| {
        c.execute("UPDATE subscription_searches SET synced_at=0", [])?;
        Ok(())
    })
    .await
    .unwrap();
    let failed = sync_sites(&db, &t(), std::slice::from_ref(&site), false).await;
    assert!(failed.is_empty(), "{failed:?}");
    drop(_guard);
    // Show more carries on below the posts shown, and the new ones are counted above.
    let more = page(
        &db,
        &t(),
        vec![site.clone()],
        options(Some(cursor), 10, false),
    )
    .await
    .unwrap();
    assert_eq!(more["posts"][0]["remoteId"], "40");
    let count: i64 = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT count(*) FROM subscription_posts WHERE sort_at>?1",
                [newest],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(count, 100);
    let reopened = page(&db, &t(), vec![site], options(None, 150, false))
        .await
        .unwrap();
    let shown = reopened["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["remoteId"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(shown[..110], ids(41..=150)[..]);
    // The sync stopped at the newest post saved before instead of reading the whole search.
    let syncs = requests.lock().unwrap().len();
    assert!(syncs < 10, "{syncs} requests");
    task.abort();
}
#[tokio::test]
async fn opening_the_feed_again_minutes_later_asks_no_site() {
    let posts: Posts = Arc::new(Mutex::new(vec![(1, "fox", 1_800_000_000)]));
    let (base, requests, _task) = booru(posts).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    page(&db, &t(), vec![site.clone()], options(None, 10, false))
        .await
        .unwrap();
    let synced = |ago: i64| {
        let db = db.clone();
        async move {
            db.call(move |c| {
                c.execute(
                    "UPDATE subscription_searches SET synced_at=?1",
                    [now() - ago],
                )?;
                Ok(())
            })
            .await
            .unwrap()
        }
    };
    synced(2 * 60).await;
    let asked = requests.lock().unwrap().len();
    sync_sites(&db, &t(), std::slice::from_ref(&site), false).await;
    assert_eq!(
        requests.lock().unwrap().len(),
        asked,
        "read two minutes ago"
    );
    synced(SYNC_EVERY.as_secs() as i64).await;
    sync_sites(&db, &t(), std::slice::from_ref(&site), false).await;
    assert!(
        requests.lock().unwrap().len() > asked,
        "the periodic sync reads it"
    );
}

#[tokio::test]
async fn unread_only_skips_read_posts_without_asking_the_site_again() {
    let posts = (1..=60)
        .map(|id| (id, "fox", 1_800_000_000 + id as i64))
        .collect();
    let (base, requests, task) = booru(Arc::new(Mutex::new(posts))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    read_feed(&db, std::slice::from_ref(&site), 40, false).await;
    let asked = requests.lock().unwrap().len();
    db.call(|c| {
            for id in 11..=60 {
                c.execute("INSERT INTO read_marks(scope,item_key,user_id,read_at) VALUES ('post',?1,?2,'2026-11-19')",
                    params![format!("fixture:{id}"), OWNER_ID])?;
            }
            Ok(())
        }).await.unwrap();
    let (shown, _) = read_feed(&db, std::slice::from_ref(&site), 40, true).await;
    assert_eq!(shown, ids(1..=10));
    assert_eq!(requests.lock().unwrap().len(), asked);
    // Everything read: the empty feed still counts posts saved above the newest one.
    db.call(|c| {
            for id in 1..=10 {
                c.execute("INSERT INTO read_marks(scope,item_key,user_id,read_at) VALUES ('post',?1,?2,'2026-11-19')",
                    params![format!("fixture:{id}"), OWNER_ID])?;
            }
            Ok(())
        }).await.unwrap();
    let empty = page(&db, &t(), vec![site], options(None, 40, true))
        .await
        .unwrap();
    assert_eq!(empty["posts"], json!([]));
    assert_eq!(empty["newestAt"], 1_800_000_060);
    task.abort();
}
#[tokio::test]
async fn changed_subscriptions_read_the_site_again() {
    let posts = vec![(1, "fox", 1_800_000_000), (2, "wolf", 1_800_000_100)];
    let (base, _, task) = booru(Arc::new(Mutex::new(posts))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox", "wolf"])).await;
    assert_eq!(
        read_feed(&db, std::slice::from_ref(&site), 40, false)
            .await
            .0,
        ["2", "1"]
    );
    subscribe(&db, json!(["fox"])).await;
    assert_eq!(read_feed(&db, &[site], 40, false).await.0, ["1"]);
    task.abort();
}
#[tokio::test]
async fn a_sync_still_reading_a_removed_search_does_not_bring_its_posts_back() {
    let posts = vec![(1, "fox", 1_800_000_000), (2, "wolf", 1_800_000_100)];
    let (base, _, task) = booru(Arc::new(Mutex::new(posts))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox", "wolf"])).await;
    let sites = vec![site.clone()];
    let reading = prepare(&db, &t(), &sites).await.unwrap().remove(0);
    // The feed opens after `wolf` is removed, while the sync still reads `~fox ~wolf`.
    subscribe(&db, json!(["fox"])).await;
    prepare(&db, &t(), &sites).await.unwrap();
    assert!(sync_row(&db, &t(), &site, &reading)
        .await
        .unwrap()
        .is_empty());
    let mut older = reading.clone();
    older.tail_at = Some(1_800_000_200);
    assert!(read_older(&db, &t(), &site, &older)
        .await
        .unwrap()
        .is_empty());
    let saved: i64 = db
        .call(|c| Ok(c.query_row("SELECT count(*) FROM subscription_posts", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(saved, 0);
    task.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_opening_reports_how_many_searches_it_has_read() {
    let posts = Arc::new(Mutex::new(vec![(1, "fox", 1_800_000_000)]));
    let (base, _, task) = booru(posts.clone()).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    // Holding the site's posts keeps its answer waiting while the feed opens.
    let (locked, release) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let held = posts.clone();
    let holder = std::thread::spawn(move || {
        let _posts = held.lock().unwrap();
        locked.0.send(()).unwrap();
        release.1.recv().unwrap();
    });
    locked.1.recv().unwrap();
    let opening = {
        let db = db.clone();
        tokio::spawn(async move { page(&db, &t(), vec![site], options(None, 40, false)).await })
    };
    let mut seen = json!(null);
    for _ in 0..200 {
        seen = progress(State(db.clone())).await.0;
        if !seen["total"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        seen,
        json!({"read": 0, "total": 1, "sites": ["Fixture"], "slowSites": [], "slowConnection": false})
    );
    release.0.send(()).unwrap();
    holder.join().unwrap();
    let first = opening.await.unwrap().unwrap();
    assert_eq!(first["posts"].as_array().unwrap().len(), 1);
    assert_eq!(
        progress(State(db.clone())).await.0,
        json!({"read": null, "total": null, "sites": null, "slowSites": [], "slowConnection": false})
    );
    task.abort();
}
/// An e621 of `fox` posts 1 to 100, newest first, whose older pages (`page=b<id>`) wait for
/// `gate`; with the requests it was sent, as `tags page=N`.
async fn gated_booru(
    gate: Arc<tokio::sync::Notify>,
) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let asked = requests.clone();
    let app = Router::new().fallback(any(move |request: Request| {
        let (gate, asked) = (gate.clone(), asked.clone());
        async move {
            let query = request.uri().query().unwrap_or("").to_owned();
            let url = reqwest::Url::parse(&format!("https://fixture.example/?{query}")).unwrap();
            let params = url.query_pairs().into_owned().collect::<HashMap<_, _>>();
            asked.lock().unwrap().push(format!("{} page={}", params["tags"], params["page"]));
            let below = match params["page"].strip_prefix('b') {
                Some(below) => {
                    gate.notified().await;
                    below.parse::<u64>().unwrap()
                }
                None => 101,
            };
            let rows = (1..below).rev().take(40).map(|id| json!({"id":id,
                "file":{"url":"https://cdn.example.com/post.jpg","ext":"jpg"},
                "preview":{"url":"https://cdn.example.com/preview.jpg"},"tags":{"general":["fox"]},
                "created_at":time::OffsetDateTime::from_unix_timestamp(1_800_000_000 + id as i64 * 60).unwrap()
                    .format(&time::format_description::well_known::Rfc3339).unwrap(),
                "relationships":{},"pools":[]})).collect::<Vec<_>>();
            Json(json!({"posts":rows})).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, requests, task)
}
/// Whether `done` holds within two seconds.
async fn eventually(done: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    done()
}
#[tokio::test]
async fn an_opening_reading_older_posts_names_the_sites() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let (base, requests, task) = gated_booru(gate.clone()).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    assert!(sync_sites(&db, &t(), std::slice::from_ref(&site), false)
        .await
        .is_empty());
    // Everything saved is read, and the search was just synced.
    db.call(|c| {
            for id in 61..=100 {
                c.execute("INSERT INTO read_marks(scope,item_key,user_id,read_at) VALUES ('post',?1,?2,'2026-11-19')",
                    params![format!("fixture:{id}"), OWNER_ID])?;
            }
            Ok(())
        }).await.unwrap();
    let before = requests.lock().unwrap().len();
    let opening = {
        let db = db.clone();
        tokio::spawn(async move { page(&db, &t(), vec![site], options(None, 40, true)).await })
    };
    let reported = db.subscription_progress.clone();
    eventually(|| reported.lock().unwrap().is_some()).await;
    assert_eq!(
        progress(State(db.clone())).await.0,
        json!({"read": 0, "total": 0, "sites": ["Fixture"], "slowSites": [], "slowConnection": false})
    );
    // The progress is set just before the page is asked for.
    assert!(eventually(|| requests.lock().unwrap().len() > before).await);
    assert_eq!(requests.lock().unwrap()[before..], ["fox page=b61"]);
    gate.notify_one();
    let shown = opening.await.unwrap().unwrap();
    assert_eq!(shown["posts"].as_array().unwrap().len(), 40);
    task.abort();
}
#[tokio::test]
async fn an_unread_opening_shows_new_posts_before_reading_older_ones() {
    let at = 1_800_000_000;
    let posts: Posts = Arc::new(Mutex::new(
        (1..=30).map(|id| (id, "fox", at + id as i64)).collect(),
    ));
    let (base, requests, task) = booru(posts.clone()).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    assert!(sync_sites(&db, &t(), std::slice::from_ref(&site), false)
        .await
        .is_empty());
    // Everything saved is read; the site has new posts and the search is due for a sync.
    db.call(|c| {
            for id in 1..=30 {
                c.execute("INSERT INTO read_marks(scope,item_key,user_id,read_at) VALUES ('post',?1,?2,'2026-11-19')",
                    params![format!("fixture:{id}"), OWNER_ID])?;
            }
            c.execute("UPDATE subscription_searches SET synced_at=0", [])?;
            Ok(())
        }).await.unwrap();
    posts
        .lock()
        .unwrap()
        .extend((31..=35).map(|id| (id, "fox", at + id as i64)));
    let before = requests.lock().unwrap().len();
    let opened = page(&db, &t(), vec![site], options(None, 40, true))
        .await
        .unwrap();
    let shown = opened["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["remoteId"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(shown, ids(31..=35));
    assert_eq!(requests.lock().unwrap()[before], "fox page=1");
    task.abort();
}
#[tokio::test]
async fn an_opening_that_is_abandoned_no_longer_reports_progress() {
    let app = Router::new().fallback(any(std::future::pending::<Json<Value>>));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    let opening = {
        let db = db.clone();
        tokio::spawn(async move { page(&db, &t(), vec![site], options(None, 40, false)).await })
    };
    while progress(State(db.clone())).await.0["total"].is_null() {
        assert!(!opening.is_finished(), "the opening never read the search");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The person leaves the page: its request is dropped while the site is silent.
    opening.abort();
    let _ = opening.await;
    assert_eq!(
        progress(State(db.clone())).await.0,
        json!({"read": null, "total": null, "sites": null, "slowSites": [], "slowConnection": false})
    );
    server.abort();
}
#[tokio::test(start_paused = true)]
async fn launching_the_app_reads_no_search_before_the_first_period() {
    let mut schedule = sync_schedule();
    let early = SYNC_EVERY - Duration::from_secs(1);
    assert!(tokio::time::timeout(early, schedule.tick()).await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_secs(2), schedule.tick())
            .await
            .is_ok()
    );
}
#[tokio::test]
async fn opening_the_feed_reads_browser_sites_the_periodic_sync_left_out() {
    let (_dir, db) = open();
    let mut site = setup(&db, "e621", "https://e621.net").await;
    let read = |synced_at| Row {
        site: 0,
        query: vec!["fox".into()],
        head: vec!["1".into()],
        tail: {
            let mut tail = Position::default();
            tail.done = true;
            tail
        },
        tail_at: Some(1),
        synced_at,
    };
    let now = 1_800_000_000;
    let stale = now - SYNC_EVERY.as_secs() as i64 - 1;
    assert!(!read(stale).behind(&site, now));
    site.base = "https://www.furaffinity.net".into();
    assert!(read(stale).behind(&site, now));
    assert!(!read(now - 60).behind(&site, now));
}
#[tokio::test]
async fn a_new_subscription_keeps_the_posts_saved_before() {
    let posts = Arc::new(Mutex::new(vec![(1, "fox", 1_800_000_000)]));
    let (base, _, task) = booru(posts.clone()).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    assert_eq!(
        read_feed(&db, std::slice::from_ref(&site), 40, false)
            .await
            .0,
        ["1"]
    );
    // The site no longer lists post 1, so only the saved copy can show it.
    *posts.lock().unwrap() = vec![(2, "wolf", 1_800_000_100)];
    subscribe(&db, json!(["fox", "wolf"])).await;
    assert_eq!(read_feed(&db, &[site], 40, false).await.0, ["2", "1"]);
    task.abort();
}
#[test]
fn saved_posts_go_when_a_search_or_the_site_changes() {
    let of = |base: &str, searches: &[&str]| json!({"engine": "e621", "base": base, "searches": searches});
    let saved = of("https://e621.net", &["fox", "wolf"]);
    let keeps = |now: Value| keeps_posts(Some(&saved), &now);
    assert!(keeps(of("https://e621.net", &["wolf", "fox", "cat"])));
    assert!(!keeps(of("https://e621.net", &["fox"])));
    assert!(!keeps(of("https://e926.net", &["fox", "wolf"])));
    assert!(!keeps_posts(None, &saved));
}
#[tokio::test]
async fn a_failing_site_is_reported_and_the_others_still_load() {
    let posts = (1..=3)
        .map(|id| (id, "fox", 1_800_000_000 + id as i64))
        .collect();
    let (base, _, task) = booru(Arc::new(Mutex::new(posts))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    db.call(|c| {
            c.execute("INSERT INTO user_booru_sites(id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at)
                VALUES ('broken',?1,'Broken','e621','http://127.0.0.1:1',0,1,1,'2026-10-12','2026-10-12')",[OWNER_ID])?;Ok(())
        }).await.unwrap();
    subscribe(&db, json!(["fox"])).await;
    let broken = Site {
        id: "broken".into(),
        name: "Broken".into(),
        base: "http://127.0.0.1:1".into(),
        ..site.clone()
    };
    let (shown, errors) = read_feed(&db, &[site, broken], 40, false).await;
    assert_eq!(shown, ["3", "2", "1"]);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["siteId"], "broken");
    task.abort();
}
#[tokio::test]
async fn a_post_dated_by_a_later_edit_never_reads_newer_than_the_post_above_it() {
    // Post 2 was uploaded before post 3, but the site dates it by an edit an hour later.
    let at = 1_800_000_000;
    let posts = vec![(3, "fox", at), (2, "fox", at + 3600), (1, "fox", at - 3600)];
    let (base, _, task) = booru(Arc::new(Mutex::new(posts))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    let first = page(&db, &t(), vec![site], options(None, 40, false))
        .await
        .unwrap();
    let shown = first["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(subs::posted)
        .collect::<Vec<_>>();
    assert_eq!(shown, [Some(at), Some(at), Some(at - 3600)]);
    task.abort();
}
#[tokio::test]
async fn a_post_read_again_keeps_the_date_it_sorts_by() {
    let (_dir, db) = open();
    setup(&db, "e621", "https://fixture.example").await;
    let shown = db
        .call(|c| {
            let post = |at: &str, score: i64| json!({"remoteId":"7","createdAt":at,"score":score});
            save_posts(c, "fixture", &[(100, post("1970-01-01T00:01:40Z", 1))])?;
            // A second search dates the same post by a later edit.
            save_posts(c, "fixture", &[(200, post("1970-01-01T00:03:20Z", 2))])?;
            Ok(c.query_row(
                "SELECT sort_at, json_extract(post,'$.createdAt'), json_extract(post,'$.score')
                     FROM subscription_posts",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )?)
        })
        .await
        .unwrap();
    assert_eq!(shown, (100, "1970-01-01T00:01:40Z".to_owned(), 2));
}
#[tokio::test]
async fn the_saved_posts_record_where_each_search_has_results() {
    let (base, _, task) = booru(Arc::new(Mutex::new(vec![(1, "wolf", 1_800_000_000)]))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["wolf score:>5", "fox"])).await;
    read_feed(&db, &[site], 40, false).await;
    let hits = db.call(|c| store::site_hits(c)).await.unwrap();
    assert_eq!(hits["wolf score:>5"], ["fixture"]);
    assert!(!hits.contains_key("fox"));
    task.abort();
}
#[tokio::test]
async fn posts_past_a_year_are_deleted_and_the_feed_ends_there() {
    let (base, _, task) = booru(Arc::new(Mutex::new(
        (1..=50)
            .map(|id| (id, "fox", now() - 400 * 86_400 + id as i64))
            .collect(),
    )))
    .await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    let first = page(&db, &t(), vec![site.clone()], options(None, 40, false))
        .await
        .unwrap();
    assert_eq!(first["posts"].as_array().unwrap().len(), 40);
    let _guard = db.subscription_feed.lock().await;
    sync_sites(&db, &t(), std::slice::from_ref(&site), false).await;
    drop(_guard);
    let (shown, _) = read_feed(&db, &[site], 40, false).await;
    assert!(shown.is_empty(), "{shown:?}");
    task.abort();
}
#[tokio::test]
async fn a_favorite_set_from_the_feed_stays_on_the_saved_post() {
    let (base, _, task) = booru(Arc::new(Mutex::new(vec![(1, "fox", 1_800_000_000)]))).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    read_feed(&db, std::slice::from_ref(&site), 40, false).await;
    set_favorited(&db, "fixture", "1", true).await.unwrap();
    let page = page(&db, &t(), vec![site], options(None, 40, false))
        .await
        .unwrap();
    assert_eq!(page["posts"][0]["favorited"], true);
    task.abort();
}
#[tokio::test]
async fn danbooru_skips_the_tags_it_has_no_posts_for() {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured = requests.clone();
    let app = Router::new().fallback(any(move |request: Request| {
            let requests = captured.clone();
            async move {
                let (path, query) = (request.uri().path().to_owned(), request.uri().query().unwrap_or("").to_owned());
                let url = reqwest::Url::parse(&format!("https://fixture.example/?{query}")).unwrap();
                let params = url.query_pairs().into_owned().collect::<HashMap<_, _>>();
                match path.as_str() {
                    "/tags.json" => {
                        requests.lock().unwrap().push("tags".into());
                        Json(json!([{"name":"fox","post_count":5},{"name":"wolf","post_count":3},{"name":"ghost_tag","post_count":0}]))
                    }
                    "/tag_aliases.json" => Json(json!([{"antecedent_name":"old_name"}])),
                    _ => {
                        requests.lock().unwrap().push(format!("{} page={}", params["tags"], params["page"]));
                        let first = !params["page"].starts_with('b') && params["tags"] == "~fox ~wolf";
                        Json(json!((first.then_some(61..=100).into_iter().flatten()).rev().map(|id| json!({
                            "id":id,"file_url":"https://cdn.example.com/file.png","tag_string_general":"fox",
                            "created_at":format!("2026-11-{:02}T00:00:00Z", id % 28 + 1)}))
                            .collect::<Vec<_>>()))
                    }
                }
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (_dir, db) = open();
    let site = setup(&db, "danbooru", &base).await;
    subscribe(&db, json!(["fox", "ghost_tag", "wolf", "owl", "old_name"])).await;
    read_feed(&db, &[site], 30, false).await;
    server.abort();
    let requests = requests.lock().unwrap();
    assert_eq!(requests.iter().filter(|r| *r == "tags").count(), 1);
    let searched = requests
        .iter()
        .filter(|r| *r != "tags")
        .flat_map(|r| {
            r.split(" page=")
                .next()
                .unwrap()
                .split(' ')
                .map(|t| t.trim_start_matches('~'))
        })
        .collect::<HashSet<_>>();
    assert_eq!(searched, HashSet::from(["fox", "wolf", "old_name"]));
}
#[tokio::test]
async fn an_unfollowed_furaffinity_artist_takes_their_inbox_posts_along() {
    let (_dir, db) = open();
    let site = setup(&db, "furaffinity", "http://127.0.0.1:9").await;
    // The first preparation records the site, which clears posts saved before.
    prepare(&db, &t(), std::slice::from_ref(&site))
        .await
        .unwrap();
    db.call(|c| {
            for (id, uploader) in [("1", json!("kept")), ("2", json!("gone")), ("3", Value::Null)] {
                let post = json!({"remoteId": id, "uploader": uploader}).to_string();
                c.execute(
                    "INSERT INTO subscription_posts(site_id,remote_id,sort_at,post) VALUES ('fixture',?1,1,?2)",
                    params![id, post],
                )?;
            }
            write_setting(c, "subscriptions.artists", &json!(["Kept"]))?;
            Ok(())
        })
        .await
        .unwrap();
    let left = |db: Database| async move {
        db.call(|c| {
            let mut s = c.prepare("SELECT remote_id FROM subscription_posts ORDER BY remote_id")?;
            let ids = s
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
        .await
        .unwrap()
    };
    // Before the watchlist is read, nobody counts as followed: nothing goes.
    prepare(&db, &t(), std::slice::from_ref(&site))
        .await
        .unwrap();
    assert_eq!(left(db.clone()).await, ["1", "2", "3"]);
    db.call(|c| store::save_seen_artists(c, "fixture", &["kept".to_owned()]))
        .await
        .unwrap();
    prepare(&db, &t(), &[site]).await.unwrap();
    // A post without an author stays: there is no one to compare.
    assert_eq!(left(db).await, ["1", "3"]);
}

#[tokio::test]
async fn the_furaffinity_inbox_carries_on_from_the_last_post_read() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let app = Router::new().fallback(any(move |uri: axum::http::Uri| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(uri.path().to_owned());
                let (id, next) = match uri.path() {
                    "/msg/submissions/" => ("9", Some("/msg/submissions/new~8@48/")),
                    "/msg/submissions/new~8@48/" => ("8", Some("/msg/submissions/new~7@48/")),
                    _ => ("7", None),
                };
                let more = next.map(|n| format!("<a class='more' href='{n}'>Next</a>")).unwrap_or_default();
                axum::response::Html(format!("<div id='messagecenter-submissions'><figure id='sid-{id}'><img src='https://t.furaffinity.net/{id}-179176320{id}.jpg'></figure>{more}</div>"))
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (_dir, db) = open();
    setup(&db, "furaffinity", &base).await;
    db.call(|c| {c.execute("UPDATE user_booru_sites SET username='fixture-owner',session_cookie='a=fake;b=fake' WHERE id='fixture'",[])?;Ok(())}).await.unwrap();
    let site = Site {
        base,
        ..boorus::site(&db, "fixture".into()).await.unwrap().unwrap()
    };
    let (shown, errors) = read_feed(&db, &[site], 1, false).await;
    assert_eq!(shown, ["9", "8", "7"]);
    assert!(errors.is_empty(), "{errors:?}");
    let pages = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.starts_with("/msg/"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        pages,
        [
            "/msg/submissions/",
            "/msg/submissions/new~8@48/",
            "/msg/submissions/new~7@48/"
        ]
    );
    task.abort();
}

#[tokio::test]
async fn searches_slower_than_their_site_usually_is_are_reported_and_learned() {
    let posts = Arc::new(Mutex::new(vec![(1, "fox", 1_800_000_000)]));
    let (base, _, task) = booru(posts).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    let sites = vec![site];
    let rows = prepare(&db, &t(), &sites).await.unwrap();
    let usual = || {
        db.call(|c| {
            Ok(
                c.query_row("SELECT usual_ms FROM subscription_sites", [], |r| {
                    r.get::<_, Option<i64>>(0)
                })?,
            )
        })
    };
    let set_usual = |ms: i64| {
        db.call(move |c| {
            c.execute("UPDATE subscription_sites SET usual_ms=?1", [ms])?;
            Ok(())
        })
    };
    let run_reported = || async {
        *db.subscription_progress.lock().unwrap() = Some(SyncProgress::default());
        run(&db, &t(), &sites, rows.clone(), sync_job, false).await;
        db.subscription_progress.lock().unwrap().take().unwrap()
    };
    assert_eq!(usual().await.unwrap(), None);
    let first = run_reported().await;
    assert!(
        first.measured.is_empty(),
        "no usual time to compare with yet"
    );
    assert!(usual().await.unwrap().is_some(), "the first run sets it");
    // A site that usually answers at once is slow now.
    set_usual(0).await.unwrap();
    let slow = run_reported().await;
    assert_eq!(
        (slow.measured, slow.slow),
        (vec!["Fixture".to_owned()], vec!["Fixture".to_owned()])
    );
    // A run moves the usual time a fifth of the way, so one run does not make slow usual.
    set_usual(100_000).await.unwrap();
    let fast = run_reported().await;
    assert!(fast.slow.is_empty());
    let moved = usual().await.unwrap().unwrap();
    assert!((80_000..100_000).contains(&moved), "{moved}");
    task.abort();
}
static THAWED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static SEARCHING: tokio::sync::Notify = tokio::sync::Notify::const_new();
fn frozen_job(_: Database, _: Transport, _: Site, _: Row) -> Work {
    Box::pin(async {
        SEARCHING.notify_one();
        THAWED.notified().await;
        Ok(Vec::new())
    })
}

#[tokio::test(start_paused = true)]
async fn a_run_the_iphone_froze_neither_warns_nor_teaches_the_usual_time() {
    let posts = Arc::new(Mutex::new(vec![(1, "fox", 1_800_000_000)]));
    let (base, _, task) = booru(posts).await;
    let (_dir, db) = open();
    let site = setup(&db, "e621", &base).await;
    subscribe(&db, json!(["fox"])).await;
    let sites = vec![site];
    let rows = prepare(&db, &t(), &sites).await.unwrap();
    db.call(|c| {
        c.execute("UPDATE subscription_sites SET usual_ms=1000", [])?;
        Ok(())
    })
    .await
    .unwrap();
    *db.subscription_progress.lock().unwrap() = Some(SyncProgress::default());
    let running = tokio::spawn({
        let (db, sites) = (db.clone(), sites.clone());
        async move { run(&db, &t(), &sites, rows, frozen_job, false).await }
    });
    SEARCHING.notified().await;
    // The app is frozen for a minute and a half, then thaws and the search ends.
    tokio::time::advance(Duration::from_secs(90)).await;
    THAWED.notify_one();
    running.await.unwrap();
    let progress = db.subscription_progress.lock().unwrap().take().unwrap();
    assert!(progress.slow.is_empty(), "{progress:?}");
    let usual = db
        .call(|c| {
            Ok(
                c.query_row("SELECT usual_ms FROM subscription_sites", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(usual, 1000);
    task.abort();
}

#[tokio::test]
async fn only_every_measured_site_being_slow_makes_the_connection_slow() {
    let (_dir, db) = open();
    let reported = |slow: &[&str]| {
        *db.subscription_progress.lock().unwrap() = Some(SyncProgress {
            measured: vec!["e621".into(), "Rule34".into()],
            slow: slow.iter().map(|s| s.to_string()).collect(),
            ..SyncProgress::default()
        });
        progress(State(db.clone()))
    };
    let one = reported(&["e621"]).await.0;
    assert_eq!(
        (one["slowSites"].clone(), one["slowConnection"].clone()),
        (json!(["e621"]), json!(false))
    );
    let both = reported(&["e621", "Rule34"]).await.0;
    assert_eq!(both["slowConnection"], true);
}
