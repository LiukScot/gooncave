use super::*;
use crate::library::NOW;
use axum::{body::to_bytes, http::Request};
use rusqlite::OptionalExtension;
use tower::ServiceExt;

async fn request(db: &Database, method: &str, path: &str) -> (u16, Value) {
    let response = routes()
        .with_state(db.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn seed(c: &rusqlite::Connection, base: &str, root: &std::path::Path) -> rusqlite::Result<()> {
    c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,{NOW},{NOW})"),params![OWNER_ID,base])?;
    c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,?2,'LOCAL','IDLE',{NOW},{NOW})"),params![OWNER_ID,root.to_string_lossy()])?;
    c.execute(
        "INSERT INTO active_library_folders (id) VALUES ('folder')",
        [],
    )?;
    // `vocabulary` has a category the tag vocabulary gave it, as a Rule34 favorite saved
    // before the app read Rule34's pages; only `read` was written from a full answer.
    for (id, category) in [
        ("stale", "general"),
        ("read", "artist"),
        ("vocabulary", "species"),
    ] {
        let path = root.join(format!("{id}.png"));
        c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,'folder','LOCAL',?2,1,{NOW},?1,'IMAGE',{NOW},{NOW})"),params![id,path.to_string_lossy()])?;
        c.execute(&format!("INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,source_url,created_at,updated_at) VALUES (?1,'old_tag','old_tag',?2,'fixture',?3,{NOW},{NOW})"),params![id,category,format!("{base}/posts/7")])?;
    }
    c.execute(
        "INSERT INTO site_tag_reads (file_id,source) VALUES ('read','fixture')",
        [],
    )?;
    Ok(())
}

#[tokio::test]
async fn rereads_each_post_until_its_site_answered_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let app = Router::new().route(
            "/posts/7.json",
            get(|| async {
                Json(json!({"post":{"id":7,"file":{"url":null},"tags":{"artist":["new_artist"],"general":["new_tag"]},"pools":[],"relationships":{}}}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let root = db.library().root.clone();
    db.call(move |c| Ok(seed(c, &base, &root)?)).await.unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    db.site_tags.update(|s| s["processed"] = json!(0)).unwrap();
    let transport = Transport {
        allow_loopback: true,
    };
    run(&db, &transport, &site, Duration::ZERO).await.unwrap();
    let first = db.site_tags.state().unwrap();
    // Read in full once, nothing is asked again.
    db.site_tags.update(|s| s["processed"] = json!(0)).unwrap();
    run(&db, &transport, &site, Duration::ZERO).await.unwrap();
    assert_eq!(db.site_tags.state().unwrap()["processed"].as_u64(), Some(0));
    server.abort();
    assert_eq!(
        (first["processed"].as_u64(), first["updated"].as_u64()),
        (Some(2), Some(2)),
        "{first}"
    );
    let tags = db
        .call(|c| {
            let mut s =
                c.prepare("SELECT file_id,tag,category FROM file_tags ORDER BY file_id,tag")?;
            let rows = s
                .query_map([], |r| {
                    Ok(format!(
                        "{}:{}:{}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(
        tags,
        [
            "read:old_tag:artist",
            "stale:new_artist:artist",
            "stale:new_tag:general",
            "vocabulary:new_artist:artist",
            "vocabulary:new_tag:general"
        ]
    );
}

#[tokio::test]
async fn a_site_marked_by_a_favorite_is_refreshed_once_nothing_else_runs() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let app = Router::new().route(
            "/posts/7.json",
            get(|| async {
                Json(json!({"post":{"id":7,"file":{"url":null},"tags":{"artist":["new_artist"]},"pools":[],"relationships":{}}}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let root = db.library().root.clone();
    db.call(move |c| Ok(seed(c, &base, &root)?)).await.unwrap();
    let transport = Transport {
        allow_loopback: true,
    };
    mark(&db, "fixture");
    // A refresh already running keeps the mark for the next sync.
    let busy = db.site_tags.running.clone().try_lock_owned().unwrap();
    refresh_waiting(&db, transport.clone()).await.unwrap();
    assert!(db.site_tags.waiting.lock().unwrap().contains("fixture"));
    drop(busy);
    refresh_waiting(&db, transport).await.unwrap();
    assert!(db.site_tags.waiting.lock().unwrap().is_empty());
    let category = || {
        db.call(|c| {
            Ok(c.query_row(
                "SELECT category FROM file_tags WHERE file_id='stale' AND tag='new_artist'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
        })
    };
    for _ in 0..100 {
        if category().await.unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(category().await.unwrap().as_deref(), Some("artist"));
    server.abort();
}

#[tokio::test]
async fn reports_missing_sites_busy_runs_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    assert_eq!(
        request(&db, "POST", "/booru-sites/missing/tags/refresh")
            .await
            .0,
        404
    );
    assert_eq!(
        request(&db, "POST", "/booru-sites/tags/refresh/cancel")
            .await
            .1["cancelled"],
        false
    );
    let held = db.site_tags.running.clone().try_lock_owned().unwrap();
    assert_eq!(
        request(&db, "POST", "/booru-sites/missing/tags/refresh")
            .await
            .1["status"],
        "busy"
    );
    assert_eq!(
        request(&db, "POST", "/booru-sites/tags/refresh/cancel")
            .await
            .1["cancelled"],
        true
    );
    drop(held);
    let root = db.library().root.clone();
    db.call(move |c| Ok(seed(c, "http://127.0.0.1:1", &root)?))
        .await
        .unwrap();
    db.call(|c| Ok(c.execute("UPDATE user_booru_sites SET enabled=0", [])?))
        .await
        .unwrap();
    let (status, refused) = request(&db, "POST", "/booru-sites/fixture/tags/refresh").await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(db.site_tags.state().unwrap()["status"], "idle");
    db.call(|c| Ok(c.execute("UPDATE user_booru_sites SET enabled=1", [])?))
        .await
        .unwrap();
    let (status, started) = request(&db, "POST", "/booru-sites/fixture/tags/refresh").await;
    assert_eq!((status, started["status"].as_str()), (200, Some("started")));
    assert_eq!(started["progress"]["total"], 2);
    assert_eq!(started["progress"]["siteId"], "fixture");
    assert!(!started.to_string().contains("fake-key"));
}
