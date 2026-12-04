use super::*;

#[test]
fn a_plain_tag_has_no_operator_wildcard_or_space() {
    assert!(plain_tag("fox") && plain_tag("red_fox") && plain_tag("fox_(character)"));
    for search in ["fox wolf", "rating:s", "fox*", "-fox", "~fox", "fox\twolf"] {
        assert!(!plain_tag(search), "{search}");
    }
}

#[tokio::test]
async fn a_single_tag_counts_as_an_artist_unless_the_vocabulary_files_it_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute_batch(
                "INSERT INTO tag_categories(tag,category) VALUES ('cat','species'),('rukis','artist'),('comic','meta');",
            )?;
            let tags = ["rukis", "desertkaiju", "grefina_(noirchaton4)", "cat", "comic", "fox score:>10", "-gore", "~a", "dra*"]
                .map(String::from);
            assert_eq!(
                artist_searches(c, &tags)?,
                ["rukis", "desertkaiju", "grefina_(noirchaton4)"]
            );
            Ok(())
        })
        .await
        .unwrap();
}
use axum::{extract::Request, response::IntoResponse, routing::any};
use std::sync::{Arc, Mutex};

use crate::db::OWNER_ID;

async fn setup(db: &Database, base: String) -> Site {
    db.call(|c| {
            c.execute("INSERT INTO user_booru_sites(id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at)
                VALUES ('fixture',?1,'Fixture','e621','https://fixture.example',0,1,0,'2026-10-12','2026-10-12')",[OWNER_ID])?;Ok(())
        }).await.unwrap();
    let mut site = boorus::site(db, "fixture".into()).await.unwrap().unwrap();
    site.base = base;
    site
}
#[tokio::test]
async fn following_an_artist_answers_before_furaffinity_does() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (asked, answer) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (reached, held) = (asked.clone(), answer.clone());
    // FurAffinity is slow: its watchlist page does not come until the test lets it.
    let app = Router::new().fallback(any(move || {
        let (reached, held) = (reached.clone(), held.clone());
        async move {
            reached.notify_one();
            held.notified().await;
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut site = setup(&db, base).await;
    site.engine = "furaffinity".into();
    site.username = Some("fixture-owner".into());
    site.cookie = Some("a=fake;b=fake".into());
    let t = Transport {
        allow_loopback: true,
    };

    let followed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        change_artist(&db, t, vec![site], json!({"artist": "Rukis"}), true),
    )
    .await
    .expect("the follow waited for FurAffinity")
    .unwrap();
    assert_eq!(followed.0["artists"], json!(["rukis"]));
    // The change still reaches FurAffinity, after the answer.
    tokio::time::timeout(std::time::Duration::from_secs(5), asked.notified())
        .await
        .expect("FurAffinity was never asked");
    answer.notify_one();
    server.abort();
}
#[test]
fn subscription_batches_use_each_engines_or_and_one_tag_where_none_is_verified() {
    let site = |engine: &str, base: &str| Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: engine.into(),
        base: base.into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let tags = || vec!["fox".to_string(), "grefina_(noirchaton4)".to_string()];
    let rule34 = site("gelbooru", "https://api.rule34.xxx");
    assert_eq!(batch_size(&rule34), 20);
    assert_eq!(any_of(&rule34, tags()), ["( fox ~ grefina_(noirchaton4) )"]);
    assert_eq!(any_of(&rule34, vec!["fox".into()]), ["fox"]);
    let e621 = site("e621", "https://e621.net");
    assert_eq!(any_of(&e621, tags()), ["~fox", "~grefina_(noirchaton4)"]);
    assert_eq!(batch_size(&site("gelbooru", "https://gelbooru.com")), 1);
    assert_eq!(batch_size(&site("moebooru", "https://yande.re")), 1);
}
#[test]
fn subscription_batches_rotate_simple_tags_and_isolate_expressions() {
    let tags = vec!["fox".into(), "wolf".into(), "bird score:>10".into()];
    assert_eq!(
        batch(&tags, 0, 40),
        (vec!["fox".into(), "wolf".into()], 2, false)
    );
    assert_eq!(
        batch(&tags, 2, 40),
        (vec!["bird score:>10".into()], 0, true)
    );
    assert_eq!(batch(&tags, 1, 1), (vec!["wolf".into()], 2, false));
    let operators = vec![
        "score:>10".into(),
        "-photo".into(),
        "~wolf".into(),
        "fox".into(),
    ];
    assert_eq!(
        batch(&operators, 0, 40),
        (vec!["score:>10".into()], 1, false)
    );
    assert_eq!(batch(&operators, 1, 40), (vec!["-photo".into()], 2, false));
    assert_eq!(batch(&operators, 2, 40), (vec!["~wolf".into()], 3, false));
}
/// A three-page FurAffinity inbox: 9 and 8 on the newest page's chain, 7 on the last page.
async fn fa_inbox(db: &Database) -> (Site, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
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
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    setup(db, base.clone()).await;
    db.call(|c| {c.execute("UPDATE user_booru_sites SET engine='furaffinity',username='fixture-owner',session_cookie='a=fake;b=fake' WHERE id='fixture'",[])?;Ok(())}).await.unwrap();
    let mut site = boorus::site(db, "fixture".into()).await.unwrap().unwrap();
    site.base = base;
    (site, requests, task)
}
fn dated(id: &str, at: &str) -> Value {
    json!({"remoteId":id,"createdAt":at})
}
#[tokio::test]
async fn pages_that_moved_since_the_last_read_are_passed_not_read_forever() {
    // A number-paged site where new posts pushed every page down: each holds posts read already.
    let app = Router::new().fallback(any(|| async {
        Json(json!((1000..1040)
            .rev()
            .map(|id| json!({"id":id,"file_url":"https://cdn.example.com/f.jpg","tags":"fox"}))
            .collect::<Vec<_>>()))
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "moebooru".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let at = Position {
        page: Some("2".into()),
        below: Some(10),
        ..Position::default()
    };
    let read = read(
        &Transport {
            allow_loopback: true,
        },
        &site,
        &["fox".into()],
        &at,
    )
    .await
    .unwrap();
    task.abort();
    assert!(read.posts.is_empty());
    assert_eq!(
        read.after(&at),
        Position {
            page: Some("6".into()),
            below: Some(10),
            ..Position::default()
        }
    );
}
#[test]
fn a_page_of_ids_that_are_not_numbers_carries_on_by_counting_the_posts_read() {
    let read = Read {
        posts: ["c", "b"]
            .iter()
            .map(|id| dated(id, "2026-10-12T00:00:00Z"))
            .collect(),
        more: true,
        page: None,
        next: None,
        skipped: 1,
    };
    assert_eq!(
        read.after(&Position::default()),
        Position {
            skip: 3,
            ..Position::default()
        }
    );
}
#[test]
fn a_post_without_a_date_stays_beside_its_neighbours() {
    let posts = [
        json!({"remoteId":"3"}),
        dated("2", "2026-10-12T00:00:00Z"),
        json!({"remoteId":"1"}),
        dated("0", "2026-10-13T00:00:00Z"),
    ];
    let day = 1_791_763_200;
    assert_eq!(run_dates(&posts, None), [day, day, day, day]);
    assert_eq!(run_dates(&[json!({"remoteId":"1"})], None), [i64::MAX]);
}
#[tokio::test]
async fn site_hits_count_a_furaffinity_artist_from_the_watchlist() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (_, _, task) = fa_inbox(&db).await;
    db.call(|c| store::save_seen_artists(c, "fixture", &["rukis".to_owned()]))
        .await
        .unwrap();
    let sites = boorus::sites(&db).await.unwrap();
    let (rukis, other) = ("rukis".to_owned(), "other".to_owned());
    let hits = db
        .call(move |c| site_hits(c, &sites, &[&rukis, &other]))
        .await
        .unwrap();
    assert_eq!(hits["rukis"], ["fixture"]);
    assert!(!hits.contains_key("other"));
    task.abort();
}
#[test]
fn a_followed_pool_is_searched_alone_and_only_on_its_own_site() {
    let site = |id: &str| Site {
        id: id.into(),
        name: id.into(),
        engine: "e621".into(),
        base: String::new(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let pools = vec![store::PoolSubscription {
        site_id: "with-pool".into(),
        site_name: "e621".into(),
        pool_id: "7".into(),
        name: "Fox Comic".into(),
        post_count: 2,
        cover_url: None,
    }];
    let tags = vec!["fox".to_owned(), "cat".to_owned()];
    let artists = vec!["rukis".to_owned(), "-dash".to_owned(), "~tilde".to_owned()];
    let own = site_searches(&tags, &artists, &pools, &site("with-pool"));
    assert_eq!(own, ["fox", "cat", "rukis", "pool:7"]);
    assert_eq!(
        site_searches(&tags, &artists, &pools, &site("other")),
        ["fox", "cat", "rukis"]
    );
    assert_eq!(batch(&own, 0, 40).0, ["fox", "cat", "rukis"]);
    assert_eq!(batch(&own, 3, 40).0, ["pool:7"]);
}
#[tokio::test]
async fn a_pool_summary_reads_name_page_count_and_first_page_cover() {
    let app = Router::new().fallback(any(|request: Request| async move {
        if request.uri().path() == "/pools/7.json" {
            return Json(json!({"id":7,"name":"Fox_Comic_","post_ids":[11,12]})).into_response();
        }
        Json(
            json!({"posts":[{"id":11,"file":{"url":"https://cdn.example.com/11.jpg","ext":"jpg"},
                "preview":{"url":"https://cdn.example.com/11-preview.jpg"},"tags":{},
                "created_at":"2026-10-12T00:00:00Z","relationships":{},"pools":[7]}]}),
        )
        .into_response()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let site = setup(&db, base).await;
    let t = Transport {
        allow_loopback: true,
    };
    let summary = explore::pool_summary(&t, &site, "7").await.unwrap();
    assert_eq!(
        summary,
        (
            "7".into(),
            "Fox Comic".into(),
            2,
            Some("https://cdn.example.com/11-preview.jpg".into())
        )
    );
    task.abort();
}

type Watched = Arc<Mutex<std::collections::BTreeSet<String>>>;
/// A FurAffinity account that watches `watched`. Only `known` artists have a page. With
/// `replace_on_watch`, every watch request first replaces the stored artist list.
async fn fake_fa(
    watched: &[&str],
    known: &[&str],
    replace_on_watch: Option<Database>,
) -> (Site, Watched, tokio::task::JoinHandle<()>) {
    let state: Watched = Arc::new(Mutex::new(watched.iter().map(|s| s.to_string()).collect()));
    let shared = state.clone();
    let known: Vec<String> = known.iter().map(|s| s.to_string()).collect();
    let app = Router::new().fallback(any(move |request: Request| {
            let (state, known, db) = (shared.clone(), known.clone(), replace_on_watch.clone());
            async move {
                let path = request.uri().path().to_owned();
                match path.trim_matches('/').split('/').collect::<Vec<_>>()[..] {
                    ["watchlist", "by", _] => {
                        let links: String = state.lock().unwrap().iter().map(|n| format!("<a href='/user/{n}/'>{n}</a>")).collect();
                        axum::response::Html(format!("<title>Buddy list -- Fur Affinity [dot] net</title>{links}")).into_response()
                    }
                    ["user", name] if known.iter().any(|k| k == name) => {
                        let prefix = if state.lock().unwrap().contains(name) { "un" } else { "" };
                        axum::response::Html(format!("<div id='pageid-userpage'><a href='/{prefix}watch/{name}/?key=abc'>Watch</a></div>")).into_response()
                    }
                    ["user", name] if name.starts_with("gone") => (
                        axum::http::StatusCode::BAD_REQUEST,
                        "<title>System Error</title>This user cannot be found.",
                    )
                        .into_response(),
                    ["user", _] => axum::response::Html("<div id='pageid-browse'></div>").into_response(),
                    ["watch", name] => {
                        state.lock().unwrap().insert(name.to_owned());
                        if let Some(db) = db {
                            db.call(|c| store::save_artists(c, &["replaced".to_owned()])).await.unwrap();
                        }
                        axum::response::Html("ok").into_response()
                    }
                    ["unwatch", name] => {
                        state.lock().unwrap().remove(name);
                        axum::response::Html("ok").into_response()
                    }
                    _ => axum::http::StatusCode::NOT_FOUND.into_response(),
                }
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "furaffinity".into(),
        base,
        username: Some("fixture-owner".into()),
        key: None,
        cookie: Some("a=fake;b=fake".into()),
        enabled: true,
        public: Value::Null,
    };
    (site, state, task)
}
fn watching(fa: &Watched) -> Vec<String> {
    fa.lock().unwrap().iter().cloned().collect()
}
async fn save_local(db: &Database, artists: &[&str]) {
    let artists: Vec<String> = artists.iter().map(|s| s.to_string()).collect();
    db.call(move |c| store::save_artists(c, &artists))
        .await
        .unwrap();
}
async fn local_and_seen(db: &Database) -> (Vec<String>, Option<Vec<String>>) {
    db.call(|c| Ok((store::artists(c)?, store::seen_artists(c, "fixture")?)))
        .await
        .unwrap()
}
#[tokio::test]
async fn the_first_artist_sync_imports_the_watchlist_and_watches_local_only_artists() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (site, fa, task) = fake_fa(
        &["artist-a", "artist-b"],
        &["artist-a", "artist-b", "local-only"],
        None,
    )
    .await;
    let t = Transport {
        allow_loopback: true,
    };
    save_local(&db, &["local-only"]).await;
    let errors = sync_artists(&db, &t, &[site]).await.unwrap();
    assert!(errors.is_empty());
    assert_eq!(watching(&fa), ["artist-a", "artist-b", "local-only"]);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, ["local-only", "artist-a", "artist-b"]);
    assert_eq!(seen.unwrap(), ["artist-a", "artist-b", "local-only"]);
    task.abort();
}
#[tokio::test]
async fn after_a_sync_removals_on_either_side_reach_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (site, fa, task) = fake_fa(
        &["artist-a", "artist-b", "artist-c"],
        &["artist-a", "artist-b", "artist-c"],
        None,
    )
    .await;
    let t = Transport {
        allow_loopback: true,
    };
    let sites = [site];
    assert!(sync_artists(&db, &t, &sites).await.unwrap().is_empty());
    save_local(&db, &["artist-a", "artist-c"]).await;
    fa.lock().unwrap().remove("artist-c");
    let errors = sync_artists(&db, &t, &sites).await.unwrap();
    assert!(errors.is_empty());
    assert_eq!(watching(&fa), ["artist-a"]);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, ["artist-a"]);
    assert_eq!(seen.unwrap(), ["artist-a"]);
    task.abort();
}
#[tokio::test]
async fn an_artist_furaffinity_does_not_know_is_reported_and_does_not_stop_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (site, fa, task) = fake_fa(&["existing"], &["existing", "real"], None).await;
    let t = Transport {
        allow_loopback: true,
    };
    save_local(&db, &["ghost", "real"]).await;
    let errors = sync_artists(&db, &t, &[site]).await.unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["siteId"], "fixture");
    assert!(errors[0]["error"].as_str().unwrap().starts_with("ghost: "));
    assert_eq!(watching(&fa), ["existing", "real"]);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, ["ghost", "real", "existing"]);
    assert_eq!(seen.unwrap(), ["existing", "real"]);
    task.abort();
}
#[tokio::test]
async fn an_artist_not_on_furaffinity_becomes_a_search_without_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (site, fa, task) = fake_fa(&[], &["real"], None).await;
    let t = Transport {
        allow_loopback: true,
    };
    save_local(&db, &["gone-artist", "real"]).await;
    let errors = sync_artists(&db, &t, &[site]).await.unwrap();
    assert!(errors.is_empty());
    assert_eq!(watching(&fa), ["real"]);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, ["real"]);
    assert_eq!(seen.unwrap(), ["real"]);
    assert_eq!(
        db.call(|c| store::searches(c)).await.unwrap(),
        ["gone-artist"]
    );
    task.abort();
}
async fn added(db: &Database, body: Value) -> (Vec<String>, Vec<String>) {
    let Json(v) = add_tag(State(db.clone()), Ok(Json(body))).await.unwrap();
    let list = |k: &str| serde_json::from_value(v[k].clone()).unwrap();
    (list("tags"), list("artists"))
}
#[tokio::test]
async fn adding_a_single_name_follows_it_only_when_it_is_an_artist() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute("INSERT INTO tag_categories (tag,category) VALUES ('nawka','artist'),('wolf','species')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        added(&db, json!({"tag":"Nawka"})).await,
        (vec![], vec!["nawka".to_owned()])
    );
    assert_eq!(
        added(&db, json!({"tag":"wolf"})).await,
        (vec!["wolf".to_owned()], vec!["nawka".to_owned()])
    );
    let (tags, artists) = added(&db, json!({"tag":"unknown_name","artist":true})).await;
    assert_eq!(tags, ["wolf"]);
    assert_eq!(artists, ["nawka", "unknown_name"]);
    let (tags, artists) = added(&db, json!({"search":"nawka2 ~wolf"})).await;
    assert_eq!(tags, ["wolf", "nawka2 ~wolf"]);
    assert_eq!(artists.len(), 2);
    let (tags, _) = added(&db, json!({"search":"-nawka"})).await;
    assert_eq!(tags.last().unwrap(), "-nawka");
}
#[tokio::test]
async fn a_search_the_vocabulary_renamed_matches_posts_under_its_new_name() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute("INSERT INTO tag_aliases(antecedent,consequent,source) VALUES ('old_artist','new_artist','e621')", [])?;
            c.execute("INSERT INTO user_booru_sites(id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at)
                VALUES ('fixture',?1,'Fixture','e621','https://fixture.invalid',0,1,0,'2026-10-12','2026-10-12')", [crate::db::OWNER_ID])?;
            crate::db::write_setting(c, "subscriptions.tags", &json!(["old_artist", "fox", "old_artist score:>5"]))?;
            Ok(())
        })
        .await
        .unwrap();
    // The tile's label reads the new name from here.
    let Json(listed) = tags(State(db.clone())).await.unwrap();
    assert_eq!(listed["aliases"], json!({"old_artist": "new_artist"}));
    // Settings counts the site where the renamed search had results.
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    let tags = vec!["old_artist".to_owned(), "fox".to_owned()];
    let post = json!({"tags": [{"tag": "new_artist", "category": "artist"}]});
    record_site_hits(&db, &[site], &tags, &[], &[(0, post)])
        .await
        .unwrap();
    let hits = db.call(|c| store::site_hits(c)).await.unwrap();
    assert_eq!(hits.get("old_artist"), Some(&vec!["fixture".to_owned()]));
    assert_eq!(hits.get("fox"), None);
}
#[test]
fn a_search_matches_posts_by_its_positive_tags_only() {
    let post: HashSet<String> = ["a", "b"].map(String::from).into();
    assert!(matches_search("a", &post));
    assert!(matches_search("a b", &post));
    assert!(!matches_search("a c", &post));
    assert!(matches_search("~a ~c", &post));
    assert!(!matches_search("~c ~d", &post));
    assert!(matches_search("a -x score:>5", &post));
    assert!(!matches_search("-x score:>5", &post));
}
#[tokio::test]
async fn a_list_emptied_at_once_is_imported_again_instead_of_unwatched() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let watched = ["a", "b", "c", "d"];
    let (site, fa, task) = fake_fa(&watched, &watched, None).await;
    let t = Transport {
        allow_loopback: true,
    };
    db.call(move |c| store::save_seen_artists(c, "fixture", &watched.map(str::to_owned)))
        .await
        .unwrap();
    let errors = sync_artists(&db, &t, &[site]).await.unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(watching(&fa), watched);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, watched);
    assert_eq!(seen.unwrap(), watched);
    task.abort();
}
#[tokio::test]
async fn a_list_emptied_at_once_keeps_an_artist_unwatched_on_furaffinity_unwatched() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let watched = ["a", "b", "c", "d"];
    let (site, fa, task) = fake_fa(&watched, &["a", "b", "c", "d", "x"], None).await;
    let t = Transport {
        allow_loopback: true,
    };
    db.call(|c| {
        store::save_seen_artists(c, "fixture", &["a", "b", "c", "d", "x"].map(str::to_owned))
    })
    .await
    .unwrap();
    save_local(&db, &["x"]).await;
    let errors = sync_artists(&db, &t, &[site]).await.unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(watching(&fa), watched);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, watched);
    assert_eq!(seen.unwrap(), watched);
    task.abort();
}
#[tokio::test]
async fn a_list_replaced_during_the_sync_is_kept_and_the_next_sync_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path(), &dir.path().join("library")).unwrap();
    let (site, fa, task) = fake_fa(&[], &["local", "replaced"], Some(db.clone())).await;
    let t = Transport {
        allow_loopback: true,
    };
    save_local(&db, &["local"]).await;
    db.call(|c| store::save_seen_artists(c, "fixture", &["kept".to_owned()]))
        .await
        .unwrap();
    let errors = sync_artists(&db, &t, std::slice::from_ref(&site))
        .await
        .unwrap();
    assert!(errors.is_empty());
    assert_eq!(watching(&fa), ["local"]);
    let (local, seen) = local_and_seen(&db).await;
    assert_eq!(local, ["replaced"]);
    // Only what this sync did on FurAffinity: the watchlist's own news wait for the next one.
    assert_eq!(seen.unwrap(), ["kept", "local"]);
    // The new list left out the artist the first sync watched, so it is unwatched, not
    // imported back as one followed on FurAffinity.
    assert!(sync_artists(&db, &t, &[site]).await.unwrap().is_empty());
    assert_eq!(watching(&fa), ["replaced"]);
    assert_eq!(local_and_seen(&db).await.0, ["replaced"]);
    task.abort();
}
