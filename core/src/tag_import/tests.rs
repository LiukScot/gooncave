use super::*;
use axum::{routing::get, Json};
use serde_json::json;
use std::io::Write;
fn export(dir: &Path, name: &str, text: &str) {
    let file = std::fs::File::create(dir.join(format!("{name}.csv.gz"))).unwrap();
    let mut gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    gzip.write_all(text.as_bytes()).unwrap();
    gzip.finish().unwrap();
}
#[test]
fn imports_quoted_csv_conflicting_aliases_categories_and_cyclic_implications() {
    let dir = tempfile::tempdir().unwrap();
    export(dir.path(),"tag_aliases","status,antecedent_name,consequent_name,reason\nactive,puppy,dog,\"two,\nlines\"\nactive,2d,invalid_tag,x\nactive,female/?,ambiguous,x\npending,old,new,x\n");
    export(dir.path(),"tag_implications","status,antecedent_name,consequent_name\nactive,dog,animal\nactive,animal,living\nactive,living,animal\n");
    export(
        dir.path(),
        "tags",
        "name,category,post_count\ndog,5,2\nplain,0,3\ndead,1,0\ninvalid,6,3\n",
    );
    stage(
        dir.path(),
        vec![
            ("dog".into(), "puppy".into()),
            ("hound".into(), "dog".into()),
        ],
        vec![("puppy".into(), "dog".into())],
    )
    .unwrap();
    let c = Connection::open(dir.path().join("vocabulary.sqlite")).unwrap();
    assert_eq!(tags::canonical(&c, "hound").unwrap(), "dog");
    assert_eq!(tags::canonical(&c, "2d").unwrap(), "2d");
    let count: i64 = c
        .query_row(
            "SELECT count(*) FROM tag_implications WHERE tag='dog'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    let category: String = c
        .query_row(
            "SELECT category FROM tag_categories WHERE tag='dog'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(category, "species");
    let count: i64 = c
        .query_row("SELECT count(*) FROM tag_categories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
}
#[test]
fn malformed_csv_is_rejected_before_replacing_the_vocabulary() {
    assert!(csv_rows(
        "name,category\ndog,1\n".as_bytes(),
        &["name", "category", "post_count"],
        |_, _| Ok(())
    )
    .is_err());
    assert!(pair(&json!({"id":1,"antecedent_name":"a"})).is_err());
}
#[tokio::test]
async fn vocabulary_replacement_is_atomic_and_preserves_custom_aliases_and_manual_categories() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    let stage_dir = tempfile::tempdir().unwrap();
    export(
        stage_dir.path(),
        "tag_aliases",
        "status,antecedent_name,consequent_name\nactive,puppy,dog\n",
    );
    export(
        stage_dir.path(),
        "tag_implications",
        "status,antecedent_name,consequent_name\nactive,dog,animal\n",
    );
    export(
        stage_dir.path(),
        "tags",
        "name,category,post_count\npuppy,5,1\n",
    );
    stage(stage_dir.path(), vec![], vec![]).unwrap();
    let path = stage_dir.path().join("vocabulary.sqlite");
    let staged = path.clone();
    db.call(move |c| {
            c.execute_batch("INSERT INTO folders (id,user_id,path,type,created_at,updated_at,status) VALUES ('f','device-owner','/example','LOCAL','now','now','IDLE');
                INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('f','f','LOCAL','a',1,'now','a','IMAGE','now','now');
                INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,created_at,updated_at) VALUES ('f','puppy','puppy','artist','MANUAL','now','now'),('f','puppy','puppy','general','E621','now','now');
                INSERT INTO tag_aliases VALUES ('puppy','custom_dog','custom'),('old','old_tag','e621');
                CREATE TRIGGER fail_import BEFORE INSERT ON tag_db_meta WHEN NEW.key='imported_at' BEGIN SELECT RAISE(ABORT,'disk failure'); END;")?;
            assert!(apply(c,&staged,"test").is_err());
            assert_eq!(tags::canonical(c,"old")?,"old_tag");
            assert_eq!(meta(c,"imported_at")?,None);
            c.execute_batch("DROP TRIGGER fail_import")?;
            apply(c,&staged,"test")?;
            assert_eq!(tags::canonical(c,"puppy")?,"custom_dog");
            assert_eq!(tags::canonical(c,"old")?,"old");
            assert_eq!(meta(c,"state")?.as_deref(),Some("ready"));
            c.execute("INSERT INTO active_library_folders (id) VALUES ('f')",[])?;
            assert!(!needs_refresh(c)?);
            c.execute("UPDATE tag_db_meta SET value='2000-01-01T00:00:00Z' WHERE key='imported_at'",[])?;
            assert!(needs_refresh(c)?);
            c.execute(&format!("INSERT INTO tag_db_meta VALUES ('attempted_at',{NOW})"),[])?;
            assert!(!needs_refresh(c)?);
            set_meta(c,"state","queued")?;
            assert!(needs_refresh(c)?);
            for (source,expected) in [("MANUAL","artist"),("E621","species")] {
                let (canonical,category):(String,String)=c.query_row("SELECT canonical_tag,category FROM file_tags WHERE source=?1",[source],|r|Ok((r.get(0)?,r.get(1)?)))?;
                assert_eq!(canonical,"custom_dog");assert_eq!(category,expected);
            }
            Ok(())
        }).await.unwrap();
}

fn gzip(text: &str) -> Vec<u8> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(text.as_bytes()).unwrap();
    gzip.finish().unwrap()
}

/// e621's export and Danbooru's API on a local port: `/export/<name>.csv.gz` and `/dan/<name>.json`.
async fn serve(danbooru: axum::Router) -> (String, tokio::task::JoinHandle<()>) {
    use axum::{extract::Path as UrlPath, http::StatusCode};
    let export = axum::Router::new().route(
        "/{file}",
        get(|UrlPath(file): UrlPath<String>| async move {
            let text = match file.as_str() {
                "tag_aliases.csv.gz" => {
                    "status,antecedent_name,consequent_name\nactive,puppy,dog\n"
                }
                "tag_implications.csv.gz" => {
                    "status,antecedent_name,consequent_name\nactive,dog,animal\n"
                }
                "tags.csv.gz" => "name,category,post_count\ndog,5,4\n",
                _ => return Err(StatusCode::NOT_FOUND),
            };
            Ok(gzip(text))
        }),
    );
    let app = axum::Router::new()
        .nest("/export", export)
        .nest("/dan", danbooru);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    (
        base,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}

fn client() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn a_refresh_imports_the_export_and_asks_danbooru_for_the_categories_it_lacks() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
        c.execute_batch("INSERT INTO folders (id,user_id,path,type,created_at,updated_at,status) VALUES ('f','device-owner','/example','LOCAL','now','now','IDLE');
            INSERT INTO active_library_folders (id) VALUES ('f');
            INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('f','f','LOCAL','a',1,'now','a','IMAGE','now','now');
            INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,created_at,updated_at) VALUES ('f','some_artist','some_artist','general','E621','now','now'),('f','puppy','puppy','general','E621','now','now');")?;
        Ok(())
    })
    .await
    .unwrap();
    let danbooru = axum::Router::new()
        .route(
            "/tag_aliases.json",
            get(|| async {
                Json(json!([{"id":9,"antecedent_name":"doggo","consequent_name":"dog"}]))
            }),
        )
        .route("/tag_implications.json", get(|| async { Json(json!([])) }))
        .route(
            "/tags.json",
            get(|| async { Json(json!([{"name":"some_artist","category":1,"post_count":12}])) }),
        );
    let (base, server) = serve(danbooru).await;
    let export = format!("{base}/export");
    let dan = format!("{base}/dan");
    refresh(
        &db,
        &Sources {
            export: &export,
            danbooru: &dan,
        },
    )
    .await
    .unwrap();
    server.abort();
    db.call(|c| {
        assert_eq!(tags::canonical(c, "puppy")?, "dog");
        assert_eq!(tags::canonical(c, "doggo")?, "dog");
        let category: String = c.query_row(
            "SELECT category FROM file_tags WHERE tag='some_artist'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(category, "artist");
        assert_eq!(meta(c, "state")?.as_deref(), Some("ready"));
        assert!(meta(c, "imported_from")?.unwrap().contains("/export"));
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_missing_export_file_fails_without_retrying() {
    let (base, server) = serve(axum::Router::new()).await;
    let dir = tempfile::tempdir().unwrap();
    let error = download(&client(), &format!("{base}/export"), "missing", dir.path())
        .await
        .unwrap_err();
    server.abort();
    assert!(error.to_string().contains("404"), "{error}");
}

#[tokio::test]
async fn relation_pages_follow_the_cursor_and_refuse_one_that_does_not_advance() {
    let pages = axum::Router::new().route(
        "/tag_aliases.json",
        get(|axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
            // A full page, then the last one below the cursor.
            Json(match q.get("page").map(String::as_str) {
                None => json!((0..PAGE_SIZE).map(|i| json!({"id": 5000 - i, "antecedent_name": format!("a{i}"), "consequent_name": "b"})).collect::<Vec<_>>()),
                Some(page) => {
                    assert_eq!(page, format!("b{}", 5001 - PAGE_SIZE));
                    json!([{"id": 1, "antecedent_name": "last", "consequent_name": "b"}])
                }
            })
        }),
    ).route(
        "/tag_implications.json",
        get(|| async { Json(json!([{"id":3,"antecedent_name":"a","consequent_name":"b"},{"id":3,"antecedent_name":"c","consequent_name":"d"}])) }),
    );
    let (base, server) = serve(pages).await;
    let dan = format!("{base}/dan");
    let rows = relations(&client(), &dan, "tag_aliases").await.unwrap();
    assert_eq!(rows.len(), PAGE_SIZE + 1);
    assert_eq!(rows.last().unwrap().0, "last");
    let error = relations(&client(), &dan, "tag_implications")
        .await
        .unwrap_err();
    server.abort();
    assert!(error.to_string().contains("did not advance"), "{error}");
}

#[tokio::test]
async fn a_category_answer_that_is_not_a_list_is_rejected() {
    let danbooru = axum::Router::new().route(
        "/tags.json",
        get(|| async { Json(json!({"error": "busy"})) }),
    );
    let (base, server) = serve(danbooru).await;
    let error = categories(&client(), &format!("{base}/dan"), vec!["wolf".into()])
        .await
        .unwrap_err();
    server.abort();
    assert!(error.to_string().contains("not an array"), "{error}");
}

#[test]
fn categories_follow_each_site_s_codes() {
    assert_eq!(category("5", true), Some("species"));
    assert_eq!(category("5", false), Some("meta"));
    assert_eq!(category("7", false), None);
    assert_eq!(category("8", true), Some("lore"));
    assert_eq!(category("9", true), None);
}

#[test]
fn waits_longer_after_each_failure_in_a_row_up_to_a_day() {
    let waits: Vec<i64> = (0..8).map(retry_delay).collect();
    assert_eq!(
        waits,
        [300, 300, 900, 3600, 21600, 86400, 86400, 86400],
        "no failure and the first failure wait 5 minutes, then 15 minutes, 1 hour, 6 hours, then a day"
    );
}

#[test]
fn counts_failures_in_a_row_until_an_import_succeeds() {
    let mut c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE tag_db_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        .unwrap();
    assert_eq!(record_failure(&mut c).unwrap(), 1);
    assert_eq!(record_failure(&mut c).unwrap(), 2);
    assert_eq!(meta(&c, "state").unwrap().as_deref(), Some("failed"));
    assert_eq!(failures(&c).unwrap(), 2);
    c.execute(
        "DELETE FROM tag_db_meta WHERE key IN ('failures','error')",
        [],
    )
    .unwrap();
    assert_eq!(record_failure(&mut c).unwrap(), 1);
}

#[test]
fn a_restart_queues_an_interrupted_import_and_a_failed_one_after_five_minutes() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE tag_db_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        .unwrap();
    let state = |state: &str, minutes_ago: i64| {
        set_meta(&c, "state", state).unwrap();
        c.execute(
            "INSERT INTO tag_db_meta (key,value) VALUES ('attempted_at',datetime('now',?1))
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [format!("-{minutes_ago} minutes")],
        )
        .unwrap();
        resume(&c).unwrap();
        meta(&c, "state").unwrap().unwrap()
    };
    assert_eq!(state("running", 0), "queued");
    assert_eq!(state("failed", 6), "queued");
    assert_eq!(
        state("failed", 1),
        "failed",
        "a failure that just happened waits for its turn"
    );
    assert_eq!(state("ready", 60), "ready");
}
