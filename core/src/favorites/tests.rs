use super::*;
use crate::booru_http::allows_local_sites;
use crate::library::NOW;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use tower::ServiceExt;
async fn request(db: &Database, method: &str, path: &str, v: Value) -> (u16, Value) {
    let response = routes()
        .with_state(db.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
#[test]
fn schedule_runs_a_full_sync_after_start_then_short_ones_and_catches_up_after_sleep() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let mut schedule = Schedule::new(start);
    assert_eq!(schedule.take(start), None);
    let full = Some(Mode::Full {
        delete_missing: false,
    });
    assert_eq!(schedule.take(start + FIRST_FULL_SYNC), full);
    let first = start + FIRST_FULL_SYNC;
    assert_eq!(schedule.take(first + SHORT_SYNC_INTERVAL / 2), None);
    assert_eq!(
        schedule.take(first + SHORT_SYNC_INTERVAL),
        Some(Mode::Short)
    );
    // A device asleep for two days runs one full sync on wake, not one per missed turn.
    let wake = first + FULL_SYNC_INTERVAL * 2;
    assert_eq!(schedule.take(wake), full);
    assert_eq!(schedule.take(wake + Duration::from_secs(60)), None);
    assert_eq!(schedule.take(wake + SHORT_SYNC_INTERVAL), Some(Mode::Short));
}
#[tokio::test]
async fn automatic_sync_starts_only_opted_in_accounts_and_skips_while_busy() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    for (id, auto) in [("auto", 1), ("manual", 0)] {
        db.call(move|c|{c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_sync_midnight,created_at,updated_at) VALUES (?1,?2,?1,'e621',?3,'fake-user','fake-key',0,1,0,?4,{NOW},{NOW})"),params![id,OWNER_ID,format!("https://{id}.example.org"),auto])?;Ok(())}).await.unwrap();
    }
    sync_automatic(&db, Mode::Short).await.unwrap();
    let queued = db.favorites.pending.lock().unwrap().clone().unwrap();
    assert_eq!(
        queued.0.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["auto"]
    );
    assert_eq!(queued.1, Mode::Short);
    assert_eq!(db.favorites.state().unwrap()["status"], "running");
    sync_automatic(
        &db,
        Mode::Full {
            delete_missing: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        db.favorites.pending.lock().unwrap().as_ref().unwrap().1,
        Mode::Short
    );
}
#[tokio::test]
async fn short_sync_stops_at_the_first_page_already_in_the_library() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let requests = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                // A full page, so a full sync would read the next one.
                let posts = (1..=remote::PAGE_SIZE)
                    .map(|id| json!({"id":id,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}))
                    .collect::<Vec<_>>();
                async move { Json(json!({ "posts": posts })) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let size = remote::PAGE_SIZE;
    db.call(move |c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            for id in 1..=size {
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,?2,'LOCAL',?3,1,{NOW},?1,'IMAGE',{NOW},{NOW})"), params![format!("file-{id}"), "folder", format!("favorite-{id}.png")])?;
                c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, id.to_string(), format!("favorite-{id}.png")])?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let mut progress = progress(&site);
    sync_site(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        Mode::Short,
        &mut progress,
    )
    .await
    .unwrap();
    server.abort();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(progress["added"], 0);
}
#[tokio::test]
async fn short_sync_stops_after_a_page_that_adds_nothing_new() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let requests = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(move |query: axum::extract::RawQuery| {
                // Favorites pages ask for `fav:`; lookups of single posts do not.
                if query.0.unwrap_or_default().contains("fav%3A") {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
                // A full page, so a full sync would read the next one.
                let posts = (1..=remote::PAGE_SIZE)
                    .map(|id| json!({"id":id,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}))
                    .collect::<Vec<_>>();
                async move { Json(json!({ "posts": posts })) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut progress = progress(&site);
    // Posts without a file cannot be saved; the next page would be read for nothing.
    let result = sync_site(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        Mode::Short,
        &mut progress,
    )
    .await;
    // Posts without a file can never be saved, so they ask for no retry.
    assert!(result.is_ok(), "{result:?}");
    server.abort();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(progress["added"], 0);
}
#[tokio::test]
async fn sync_does_not_restore_a_favorite_removed_after_its_page_was_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let app=axum::Router::new().route("/posts.json",axum::routing::get(||async{Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.favorites
        .changes
        .lock()
        .unwrap()
        .insert(("fixture".into(), "7".into()), true);
    let mut progress = progress(&site);
    let result = sync_site(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        Mode::Full {
            delete_missing: false,
        },
        &mut progress,
    )
    .await;
    server.abort();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(progress["skipped"], 1);
    assert_eq!(progress["added"], 0);
}
#[tokio::test]
async fn a_removed_favorite_whose_file_stays_can_be_removed_again_or_favorited_on_the_site() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let app = axum::Router::new()
            .route(
                "/posts.json",
                axum::routing::get(|| async {
                    Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))
                }),
            )
            .fallback(|| async { Json(json!({})) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    library::scan(&db).await.unwrap();
    // A folder where the file should be makes its deletion fail on every system.
    let path = db.library().root.join("favorite-x-7.png");
    std::fs::create_dir(&path).unwrap();
    let saved = path.to_string_lossy().into_owned();
    let root = db.library().root.to_string_lossy().into_owned();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, base])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,path,size_bytes,mtime,sha256,media_type,location_type,created_at,updated_at) SELECT 'f',id,?1,1,{NOW},'cafe','IMAGE','LOCAL',{NOW},{NOW} FROM folders WHERE path=?2"), params![saved, root])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','7',?2,{NOW},{NOW})"), params![OWNER_ID, saved])?;
            decline(c, "fixture", "7", true)
        })
        .await
        .unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    assert!(remove_local(&db, &site, "7").await.is_err());
    let state = async || {
        db.call(|c| {
            Ok((
                c.query_row("SELECT count(*) FROM favorite_items", [], |r| {
                    r.get::<_, i64>(0)
                })?,
                removed(c, "fixture", "7")?,
                !declined(c, "fixture", &["7".to_owned()])?.is_empty(),
            ))
        })
        .await
        .unwrap()
    };
    assert_eq!(
        state().await,
        (1, true, true),
        "the link stays for a retry, but is no favorite"
    );

    // The page was asked for before the removal.
    let posts = [json!({"remoteId": "7"})];
    mark_refavorited(&db, &site, &posts, "2020-01-01T00:00:00.000Z".into())
        .await
        .unwrap();
    assert!(state().await.1);

    // The person favorited it on the site. A short sync stops at a page it already has.
    db.call(|c| {
        c.execute(
            "UPDATE favorite_choices SET changed_at='2020-01-01T00:00:00.000Z'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let t = Transport {
        allow_loopback: true,
    };
    sync_site(&db, &t, &site, Mode::Short, &mut progress(&site))
        .await
        .unwrap();
    server.abort();
    assert_eq!(
        state().await,
        (1, false, true),
        "a favorite again, which automatic favoriting still leaves alone"
    );

    // Removed again, with the file no longer blocked.
    db.call(|c| decline(c, "fixture", "7", true)).await.unwrap();
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, b"x").unwrap();
    assert!(remove_local(&db, &site, "7").await.unwrap());
    assert!(!path.exists());
    assert_eq!(state().await, (0, true, true));
}
#[tokio::test]
async fn a_favorite_that_can_never_be_saved_does_not_stop_removals() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    // Post 7 has no file, as a deleted post or one the site keeps to itself.
    let app=axum::Router::new().route("/posts.json",axum::routing::get(||async{Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // Post 8 was unfavorited on the site.
    db.call(|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8','old-copy.png',{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
    let mut progress = progress(&site);
    let result = sync_site(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        Mode::Full {
            delete_missing: true,
        },
        &mut progress,
    )
    .await;
    server.abort();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(progress["removed"], 1);
    // Post 7 is in the log, not among the errors: no retry can save it.
    assert_eq!(progress["errors"], json!([]));
}
#[tokio::test]
async fn sync_follows_choices_another_device_made_after_its_page_was_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let worker = db.clone();
    // The choices arrive while the site answers: 7 was removed, 8 favorited.
    let app = axum::Router::new().route(
            "/posts.json",
            axum::routing::get(move || async move {
                worker
                    .call(|c| {
                        let at = library::iso_millis(SystemTime::now());
                        take_choice(c, "fixture", "7", "removed", &at)?;
                        take_choice(c, "fixture", "8", "favorite", &at)
                    })
                    .await
                    .unwrap();
                Json(json!({"posts":[{"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{}}]}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.call(|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8','new-copy.png',{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
    let mut progress = progress(&site);
    let t = Transport {
        allow_loopback: true,
    };
    let mode = Mode::Full {
        delete_missing: true,
    };
    sync_site(&db, &t, &site, mode, &mut progress)
        .await
        .unwrap();
    server.abort();
    assert_eq!(progress["skipped"], 1, "{progress}");
    assert_eq!(progress["errors"], json!([]));
    assert_eq!(progress["removed"], 0);
    assert!(db.call(|c| removed(c, "fixture", "7")).await.unwrap());
}
#[tokio::test]
async fn an_invalid_post_id_does_not_keep_the_others_removed() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
            decline(c, "fixture", "7", true)?;
            c.execute("UPDATE favorite_choices SET changed_at='2020-01-01T00:00:00.000Z'", [])?;
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','https://example.org','fake-user','fake-key',0,1,0,{NOW},{NOW})"), [OWNER_ID])?;
            Ok(())
        })
        .await
        .unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    let posts = [json!({"remoteId": "7"}), json!({"remoteId": "../8"})];
    let listed = library::iso_millis(SystemTime::now());
    mark_refavorited(&db, &site, &posts, listed).await.unwrap();
    assert!(!db.call(|c| removed(c, "fixture", "7")).await.unwrap());
}
#[tokio::test]
async fn sync_keeps_favorites_added_after_its_remote_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let app = axum::Router::new().route(
        "/posts.json",
        axum::routing::get(|| async { Json(json!({"posts":[]})) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.call(|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8','new-copy.png',{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
    db.favorites
        .changes
        .lock()
        .unwrap()
        .insert(("fixture".into(), "8".into()), false);
    sync_site(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        Mode::Full {
            delete_missing: true,
        },
        &mut progress(&site),
    )
    .await
    .unwrap();
    db.call(|c| {
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM favorite_items WHERE provider='fixture' AND remote_id='8'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    })
    .await
    .unwrap();
    server.abort();
}
#[tokio::test]
async fn sync_validates_accounts_reports_busy_and_cancels_queued_work_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    assert_eq!(
        request(&db, "POST", "/favorites/sync", json!({})).await.0,
        400
    );
    db.call(|c|{c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('example',?1,'Example','e621','https://example.org','fake-user','fake-key',0,1,0,{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
    db.call(|c|{c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('browse-only',?1,'Browse only','danbooru','https://browse.example.org',0,1,1,{NOW},{NOW})"),[OWNER_ID])?;Ok(())}).await.unwrap();
    for v in [
        json!({"providers":[]}),
        json!({"providers":["missing"]}),
        json!({"deleteMissing":"true"}),
    ] {
        assert_eq!(request(&db, "POST", "/favorites/sync", v).await.0, 400);
    }
    let (status, result) = request(&db, "POST", "/favorites/sync", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(result["status"], "started");
    assert!(!result.to_string().contains("fake-key"));
    assert_eq!(
        request(&db, "POST", "/favorites/sync", json!({})).await.1["status"],
        "busy"
    );
    assert_eq!(
        request(&db, "POST", "/favorites/sync/cancel", json!({}))
            .await
            .1["status"],
        "cancelling"
    );
    let worker = tokio::spawn(watch(db.clone()));
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while db.favorites.state().unwrap()["status"] == "running" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let state = db.favorites.state().unwrap();
    assert_eq!(state["status"], "error");
    assert!(state["message"].as_str().unwrap().contains("cancelled"));
    worker.abort();
    let _ = worker.await;

    db.call(|c| {
        c.execute(
            "UPDATE user_booru_sites SET base_url='http://127.0.0.1:1' WHERE id='example'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let (status,error)=request(&db,"POST","/explore/favorite",json!({"siteId":"example","remoteId":"7","fileUrl":"/explore/media/file.png?siteId=example&u=fake&s=fake"})).await;
    assert_eq!(status, 502, "{error}");
    assert!(!error.to_string().contains("Invalid file address"));
    db.call(|c| {
        let owed: i64 = c.query_row("SELECT count(*) FROM pending_favorites", [], |r| r.get(0))?;
        assert_eq!(
            owed, 0,
            "a favorite the site never accepted is not retried later"
        );
        Ok(())
    })
    .await
    .unwrap();
    let (status, _) = request(
        &db,
        "POST",
        "/explore/favorite",
        json!({"siteId":"example","remoteId":"../7"}),
    )
    .await;
    assert_eq!(status, 400);
}
#[tokio::test]
async fn a_favorite_removed_while_it_waited_to_resume_is_not_added_back() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let app = axum::Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async { Json(json!({})) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, base])?;
            set_pending(c, "fixture", "7", true)?;
            decline(c, "fixture", "7", true)
        })
        .await
        .unwrap();
    // Its row was read before the person unfavorited the post, which deleted it.
    resume_one(
        &db,
        &Transport {
            allow_loopback: true,
        },
        "fixture",
        "7",
    )
    .await
    .unwrap();
    server.abort();
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    let still_declined = db
        .call(|c| declined(c, "fixture", &["7".to_owned()]))
        .await
        .unwrap();
    assert!(still_declined.contains("7"));
}
#[tokio::test]
async fn a_favorite_whose_import_did_not_finish_stays_owed_and_is_asked_to_the_site_again() {
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xff, 0xff, 0x3f, 0x00, 0x05, 0xfe, 0x02, 0xfe, 0xa7, 0x35, 0x81, 0x84, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let file_url = format!("{base}/file.png");
    let app = axum::Router::new()
        .route(
            "/favorites.json",
            axum::routing::post(|| async { Json(json!({})) }),
        )
        .route("/file.png", axum::routing::get(|| async { PNG }))
        .route(
            "/posts/7.json",
            axum::routing::get(move || {
                let url = file_url.clone();
                async move {
                    Json(
                        json!({"id":7,"file":{"url":url,"ext":"png","width":1,"height":1},
                            "preview":{"url":url},"score":{"total":1},"tags":{"general":["x"]},
                            "pools":[],"relationships":{}}),
                    )
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let site_base = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, site_base])?;
            set_pending(c, "fixture", "7", true)
        })
        .await
        .unwrap();
    resume_pending(
        &db,
        &Transport {
            allow_loopback: true,
        },
    )
    .await;
    server.abort();
    db.call(|c| {
        let saved: i64 = c.query_row(
            "SELECT count(*) FROM favorite_items WHERE remote_id='7'",
            [],
            |r| r.get(0),
        )?;
        let owed: i64 = c.query_row("SELECT count(*) FROM pending_favorites", [], |r| r.get(0))?;
        // The fixture's media address is loopback, which the import refuses: the favorite stays owed.
        assert_eq!((saved, owed), (0, 1));
        Ok(())
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn a_favorite_hidden_by_a_removal_between_two_pages_is_not_removed() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let post =
        |id: usize| json!({"id":id,"file":{"url":null},"tags":{},"pools":[],"relationships":{}});
    // Post 1 is unfavorited on the site after the first page is read, so 51 moves to page 1
    // and the second page starts at 52.
    let app = axum::Router::new().route(
        "/posts.json",
        axum::routing::get(
            move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
                let first = asked.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    let ids = match (q["page"].as_str(), first) {
                        ("1", true) => 1..=50,
                        ("1", false) => 2..=51,
                        _ => 52..=60,
                    };
                    Json(json!({"posts": ids.map(post).collect::<Vec<_>>()}))
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // 51 is still a favorite on the site; 99 was really unfavorited.
    db.call(|c| {
        for id in ["51", "99"] {
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, id, format!("{id}.png")])?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let mut progress = progress(&site);
    let t = Transport {
        allow_loopback: true,
    };
    let mode = Mode::Full {
        delete_missing: true,
    };
    let result = sync_site(&db, &t, &site, mode, &mut progress).await;
    server.abort();
    assert!(result.is_ok(), "{result:?}");
    let kept = db
        .call(|c| {
            let mut s = c.prepare("SELECT remote_id FROM favorite_items ORDER BY remote_id")?;
            let rows = s.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .unwrap();
    assert_eq!(kept, ["51"]);
}
#[tokio::test]
async fn a_failed_tap_on_an_owed_favorite_keeps_it_owed() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
        c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','http://127.0.0.1:1','fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID])?;
        set_pending(c, "fixture", "7", true)
    })
    .await
    .unwrap();
    let (status, _) = request(
        &db,
        "POST",
        "/explore/favorite",
        json!({"siteId": "fixture", "remoteId": "7"}),
    )
    .await;
    assert_ne!(status, 200);
    assert!(is_pending(&db, "fixture", "7").await.unwrap());
}
/// A registered site with favorite 7. The channel says when its file is asked for, and each
/// permit of the semaphore lets one request have it.
async fn held_download(
    db: &Database,
) -> (
    Site,
    tokio::sync::mpsc::Receiver<()>,
    std::sync::Arc<tokio::sync::Semaphore>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let post = json!({"id":7,"file":{"url":format!("{base}/file.png"),"ext":"png"},"tags":{"general":["x"]},"pools":[],"relationships":{}});
    let (asked, asks) = tokio::sync::mpsc::channel(1);
    let send = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    let gate = send.clone();
    let mut picture = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(64, 64)
        .write_to(&mut picture, image::ImageFormat::Png)
        .unwrap();
    let picture = picture.into_inner();
    let single = post.clone();
    let app = axum::Router::new()
        .route("/favorites.json", post_route())
        .route(
            "/posts/{id}",
            get(move || async move { Json(json!({ "post": single })) }),
        )
        .route(
            "/posts.json",
            get(move || async move { Json(json!({ "posts": [post] })) }),
        )
        .route(
            "/file.png",
            get(move || async move {
                asked.send(()).await.unwrap();
                gate.acquire().await.unwrap().forget();
                picture
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let seeded = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            Ok(())
        })
        .await
        .unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base,
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    (site, asks, send)
}
fn post_route() -> axum::routing::MethodRouter {
    post(|| async { Json(json!({})) })
}
/// Files in the library and favorites, as `files,favorites`.
async fn saved_counts(db: &Database) -> String {
    db.call(|c| {
        Ok(c.query_row(
            "SELECT (SELECT count(*) FROM files) || ',' || (SELECT count(*) FROM favorite_items)",
            [],
            |r| r.get(0),
        )?)
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn a_favorite_removed_while_its_file_downloads_stays_removed() {
    if !allows_local_sites(
        "favorites::tests::a_favorite_removed_while_its_file_downloads_stays_removed",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let (site, mut asks, send) = held_download(&db).await;
    let t = Transport {
        allow_loopback: true,
    };
    for (from_sync, other_device) in [(false, false), (true, false), (false, true), (true, true)] {
        db.favorites.changes.lock().unwrap().clear();
        db.call(|c| {
            c.execute("DELETE FROM favorite_choices", [])?;
            set_pending(c, "fixture", "7", true)
        })
        .await
        .unwrap();
        let (worker, site, t) = (db.clone(), site.clone(), t.clone());
        let import = tokio::spawn(async move {
            if from_sync {
                let mode = Mode::Full {
                    delete_missing: false,
                };
                sync_site(&worker, &t, &site, mode, &mut progress(&site)).await
            } else {
                resume_one(&worker, &t, &site.id, "7").await
            }
        });
        asks.recv().await.unwrap();
        {
            let _writes = tokio::time::timeout(Duration::from_secs(5), db.favorites.writes.lock())
                .await
                .expect("a download kept the other favorite changes waiting");
            if other_device {
                let later = SystemTime::now() + Duration::from_secs(1);
                db.call(move |c| {
                    take_choice(c, "fixture", "7", "removed", &library::iso_millis(later))
                })
                .await
                .unwrap();
            } else {
                db.call(|c| set_pending(c, "fixture", "7", false))
                    .await
                    .unwrap();
                db.favorites
                    .changes
                    .lock()
                    .unwrap()
                    .insert(("fixture".into(), "7".into()), true);
            }
        }
        send.add_permits(1);
        import.await.unwrap().unwrap();
        assert_eq!(
            saved_counts(&db).await,
            "0,0",
            "from sync: {from_sync}, on another device: {other_device}"
        );
    }
}
#[tokio::test]
async fn a_favorite_saved_by_two_requests_at_once_is_saved_once() {
    if !allows_local_sites(
        "favorites::tests::a_favorite_saved_by_two_requests_at_once_is_saved_once",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let (site, mut asks, send) = held_download(&db).await;
    let t = Transport {
        allow_loopback: true,
    };
    db.call(|c| set_pending(c, "fixture", "7", true))
        .await
        .unwrap();
    let resume = || {
        let (db, t, site) = (db.clone(), t.clone(), site.id.clone());
        tokio::spawn(async move { resume_one(&db, &t, &site, "7").await })
    };
    let (first, second) = (resume(), resume());
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(5), asks.recv())
            .await
            .expect("one download waited for the other")
            .unwrap();
    }
    send.add_permits(2);
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(saved_counts(&db).await, "1,1");
}
#[tokio::test]
async fn an_owed_favorite_removed_before_its_turn_is_not_sent_to_the_site() {
    if !allows_local_sites(
        "favorites::tests::an_owed_favorite_removed_before_its_turn_is_not_sent_to_the_site",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let (_, mut asks, send) = held_download(&db).await;
    send.add_permits(1);
    let t = Transport {
        allow_loopback: true,
    };
    db.call(|c| decline(c, "fixture", "7", true)).await.unwrap();
    resume_one(&db, &t, "fixture", "7").await.unwrap();
    let removed = db
        .call(|c| declined(c, "fixture", &["7".to_owned()]))
        .await
        .unwrap();
    assert!(!removed.is_empty(), "it was made a favorite again");
    assert!(asks.try_recv().is_err());
    assert_eq!(saved_counts(&db).await, "0,0");
}
#[tokio::test]
async fn an_owed_favorite_that_can_never_be_saved_is_dropped_and_other_failures_stay_owed() {
    use axum::{http::StatusCode, response::IntoResponse, routing::any, Router};
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    // Post 9 was deleted; the site accepts post 8, whose file it no longer has, and refuses
    // post 7 for another reason.
    let app = Router::new().fallback(any(|request: Request<Body>| async move {
            let path = request.uri().path().to_owned();
            let body = to_bytes(request.into_body(), 1000).await.unwrap();
            match path.as_str() {
                "/favorites.json" if body.ends_with(b"post_id=8") => Json(json!({})).into_response(),
                "/favorites.json" => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
                "/posts/9.json" => Json(json!({"id": 9, "flags": {"deleted": true}})).into_response(),
                "/posts/7.json" => Json(json!({"id": 7, "flags": {"deleted": false}, "file": {"url": null}, "tags": {}, "pools": [], "relationships": {}})).into_response(),
                "/posts.json" => Json(json!({"posts": []})).into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"), params![OWNER_ID, base])?;
            set_pending(c, "fixture", "9", true)?;
            set_pending(c, "fixture", "8", true)?;
            set_pending(c, "fixture", "7", true)
        })
        .await
        .unwrap();
    resume_pending(
        &db,
        &Transport {
            allow_loopback: true,
        },
    )
    .await;
    server.abort();
    let owed = db
        .call(|c| {
            let mut statement =
                c.prepare("SELECT remote_id FROM pending_favorites ORDER BY remote_id")?;
            let ids = statement
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
        .await
        .unwrap();
    assert_eq!(owed, ["7"]);
}
#[test]
fn a_sync_takes_1_to_32_valid_provider_ids_or_every_provider() {
    assert_eq!(wanted_providers(None).unwrap(), None);
    assert_eq!(
        wanted_providers(Some(&json!(["e621", "dan"]))).unwrap(),
        Some(HashSet::from(["e621".to_owned(), "dan".to_owned()]))
    );
    for invalid in [
        json!([]),
        json!("e621"),
        json!(vec!["x"; 33]),
        json!([""]),
        json!([1]),
    ] {
        assert!(wanted_providers(Some(&invalid)).is_err(), "{invalid}");
    }
}
#[test]
fn a_sync_runs_on_the_sites_chosen_or_every_site_ready_for_it() {
    let site = |id: &str, engine: &str, key: Option<&str>, enabled: bool, preset: Value| Site {
        id: id.into(),
        name: id.into(),
        engine: engine.into(),
        base: "https://example.test".into(),
        username: Some("reader".into()),
        key: key.map(Into::into),
        cookie: None,
        enabled,
        public: json!({ "presetKey": preset }),
    };
    let all = || {
        vec![
            site("ready", "e621", Some("key"), true, json!("e621")),
            site("no-key", "danbooru", None, true, Value::Null),
            site("off", "e621", Some("key"), false, Value::Null),
            site("no-favorites", "moebooru", Some("key"), true, Value::Null),
        ]
    };
    let ids = |sites: Vec<Site>| sites.into_iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(ids(chosen_sites(all(), None).unwrap()), ["ready"]);
    let by_preset = HashSet::from(["e621".to_owned(), "no-key".to_owned()]);
    assert_eq!(
        ids(chosen_sites(all(), Some(&by_preset)).unwrap()),
        ["ready", "no-key"]
    );
    let gone = HashSet::from(["deleted".to_owned()]);
    assert!(chosen_sites(all(), Some(&gone)).is_err());
    let unusable = HashSet::from(["off".to_owned(), "no-favorites".to_owned()]);
    assert!(chosen_sites(all(), Some(&unusable)).is_err());
}

/// What a full sync of three saved favorites leaves in `missing_favorites`. The answers to the
/// listing requests are `listings`, in order; the last one repeats.
async fn missing_after_full_syncs(listings: Vec<Value>, syncs: usize) -> (Vec<String>, bool) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().route(
        "/posts.json",
        axum::routing::get(move || {
            let n = asked.fetch_add(1, Ordering::SeqCst).min(listings.len() - 1);
            let answer = listings[n].clone();
            async move {
                match answer.is_null() {
                    true => Err(axum::http::StatusCode::SERVICE_UNAVAILABLE),
                    false => Ok(Json(json!({ "posts": answer }))),
                }
            }
        }),
    );
    missing_after(app, "e621", syncs).await
}
/// What `syncs` full syncs of the site `app` serves leave noted about the saved favorites 1, 2
/// and 3: those missing, and whether the list counts as read.
async fn missing_after(app: axum::Router, engine: &str, syncs: usize) -> (Vec<String>, bool) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: engine.into(),
        base: format!("http://{}", listener.local_addr().unwrap()),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    db.call(|c| {
        c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
        for id in ["1", "2", "3"] {
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,'folder','LOCAL',?2,1,{NOW},?1,'IMAGE',{NOW},{NOW})"), params![id, format!("favorite-{id}.png")])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, id, format!("favorite-{id}.png")])?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let t = Transport {
        allow_loopback: true,
    };
    let mode = Mode::Full {
        delete_missing: false,
    };
    for _ in 0..syncs {
        // A post that cannot be imported again fails the sync, not the note about the list.
        let _ = sync_site(&db, &t, &site, mode, &mut progress(&site)).await;
    }
    server.abort();
    db.call(|c| {
        let mut s = c.prepare("SELECT remote_id FROM missing_favorites ORDER BY remote_id")?;
        let missing = s
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let listed = c.query_row("SELECT count(*) = 1 FROM favorite_listings", [], |r| {
            r.get(0)
        })?;
        Ok((missing, listed))
    })
    .await
    .unwrap()
}
/// Posts as e621 lists them; `true` when the site still has the file.
fn listing(posts: &[(usize, bool)]) -> Value {
    posts.iter().map(|(id, file)| json!({"id":id,"file":{"url":file.then(|| format!("https://cdn.example.com/{id}.png")),"ext":"png"},"tags":{},"pools":[],"relationships":{}})).collect()
}

#[tokio::test]
async fn a_full_sync_notes_the_favorites_whose_post_or_file_is_gone_from_the_site() {
    let (missing, listed) =
        missing_after_full_syncs(vec![listing(&[(1, true), (2, false)])], 1).await;
    assert_eq!(missing, ["2", "3"]);
    assert!(listed);
}

#[tokio::test]
async fn a_favorite_the_second_reading_finds_or_that_comes_back_is_not_missing() {
    let all = listing(&[(1, true), (2, true), (3, true)]);
    let two = listing(&[(1, true), (2, true)]);
    // 3 slipped between two pages of the first reading.
    let (missing, _) = missing_after_full_syncs(vec![two.clone(), all.clone()], 1).await;
    assert!(missing.is_empty(), "{missing:?}");
    // 3 was gone from both readings of the first sync, and is back in the second sync.
    let (missing, _) = missing_after_full_syncs(vec![two.clone(), two, all], 2).await;
    assert!(missing.is_empty(), "{missing:?}");
}

#[tokio::test]
async fn a_list_that_could_not_be_checked_vouches_for_nothing() {
    let (missing, listed) =
        missing_after_full_syncs(vec![listing(&[(1, true)]), Value::Null], 1).await;
    assert!(missing.is_empty());
    assert!(!listed);
}

#[tokio::test]
async fn a_gelbooru_page_whose_posts_were_all_deleted_does_not_end_the_list() {
    let app = axum::Router::new().route(
        "/index.php",
        axum::routing::get(
            |axum::extract::Query(query): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| async move {
                let post =
                    |id: usize| format!("<a href='?page=post&amp;s=view&amp;id={id}'>post</a>");
                let link = |pid: usize| {
                    format!("<a href='#' onclick=\"document.location='?pid={pid}'\">page</a>")
                };
                let (posts, links) = match query["pid"].as_str() {
                    "0" => (post(1), link(50)),
                    "50" => (String::new(), link(0) + &link(100)),
                    _ => (post(3), link(50)),
                };
                axum::response::Html(format!(
                    "Favorites {posts}<div id='paginator'>{links}</div>"
                ))
            },
        ),
    );
    let (missing, listed) = missing_after(app, "gelbooru", 1).await;
    assert_eq!(missing, ["2"]);
    assert!(listed);
}
