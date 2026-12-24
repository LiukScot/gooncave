use super::*;

#[tokio::test]
async fn a_slow_file_search_does_not_hold_up_tag_suggestions() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let (finish, finished) = std::sync::mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    // Holds the reading connection, so a search that uses it has to wait.
    let slow = tokio::spawn({
        let db = db.clone();
        async move {
            db.read(move |_| {
                started.send(()).unwrap();
                finished.recv().unwrap();
                Ok(())
            })
            .await
        }
    });
    running.await.unwrap();
    let search = tokio::spawn(list(State(db.clone()), Query(HashMap::new())));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        !search.is_finished(),
        "the file search took the main connection"
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), db.call(|_| Ok(())))
        .await
        .expect("a suggestion waited for the file search")
        .unwrap();
    finish.send(()).unwrap();
    slow.await.unwrap().unwrap();
    let _ = search.await.unwrap().unwrap();
}

#[test]
fn seed_weights_are_stable() {
    // Pinned values: changing them reorders every saved shuffle seed.
    assert_eq!(
        seed_weights("abc"),
        [791922743, 962823198, 248203565, 1375763090, 815402499, 907246436, 145783305]
    );
    assert_eq!(
        seed_weights("é1"),
        [1415252771, 1136159234, 3934891, 1560683460, 1085369873, 68637976, 1285968583]
    );
}

#[tokio::test]
async fn the_list_says_which_files_have_relatives_and_a_silent_page_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('child', 'd', '/library/a.png', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('parent', 'd', '/library/b.png', 1, {NOW}, 'b', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('lone', 'd', '/library/c.png', 1, {NOW}, 'c', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('unknown', 'd', '/library/d.png', 1, {NOW}, 'd', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                "))?;
                save_relations(c, "child", "site", "1", &json!({"parentId": "9", "hasChildren": false}))?;
                save_relations(c, "parent", "site", "2", &json!({"parentId": null, "hasChildren": true}))?;
                save_relations(c, "lone", "site", "3", &json!({"parentId": null, "hasChildren": false}))?;
                save_relations(c, "child", "site", "1", &json!({"remoteId": "1"}))?;
                Ok(())
            })
            .await
            .unwrap();
    let Json(page) = list(State(database), Query(HashMap::new())).await.unwrap();
    let has = |id: &str| {
        page["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["id"] == id)
            .unwrap()["hasRelations"]
            .clone()
    };
    assert_eq!(
        [has("child"), has("parent"), has("lone"), has("unknown")],
        [json!(true), json!(true), json!(false), json!(false)]
    );
}

#[tokio::test]
async fn the_list_narrows_to_files_on_this_device() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('here', 'd', '/library/a.png', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('away', 'd', '/library/b.png', 1, {NOW}, 'b', 'IMAGE', 'REMOTE', {NOW}, {NOW});
                "))?;
                Ok(())
            })
            .await
            .unwrap();
    let ask = |location: &str| {
        Query(HashMap::from([(
            "location".to_owned(),
            location.to_owned(),
        )]))
    };
    let Json(page) = list(State(database.clone()), ask("LOCAL")).await.unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["files"][0]["id"], "here");
    assert!(list(State(database), ask("ELSEWHERE")).await.is_err());
}

#[tokio::test]
async fn waiting_records_are_counted_by_what_they_wait_for() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let here = "a".repeat(64);
    let gone = "b".repeat(64);
    let away = "c".repeat(64);
    let binned = "d".repeat(64);
    let removed = "e".repeat(64);
    let counts = database
        .call(move |c| {
            c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.png', 1, {NOW}, '{here}', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('g', 'd', '/library/d.png', 1, {NOW}, '{binned}', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO trash (sha256, trashed_at) VALUES ('{gone}', {NOW}), ('{binned}', {NOW});
                    INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
                      ('tag', '[\"{gone}\",\"wolf\",\"E621\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{binned}\",\"wolf\",\"url:https://e6ai.net\"]', '{{}}', {NOW}, 0),
                      ('vote', '[\"{gone}\"]', '{{}}', {NOW}, 0),
                      ('file', '[\"{removed}\"]', '{{}}', {NOW}, 3),
                      ('vote', '[\"{removed}\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{away}\",\"wolf\",\"E621\"]', '{{}}', {NOW}, 0),
                      ('favorite', '[\"url:https://e6ai.net\",\"1\"]', '{{\"sha256\":\"{away}\"}}', {NOW}, 0),
                      ('tag', '[\"{here}\",\"wolf\",\"url:https://e6ai.net\"]', '{{}}', {NOW}, 0),
                      ('read_post', '[\"url:https://e6ai.net\",\"1\"]', '{{}}', {NOW}, 0),
                      ('favorite_choice', '[\"url:https://e6ai.net\",\"1\"]', '{{}}', {NOW}, 0),
                      ('setting', '[\"newer.setting\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{here}\",\"fur\",\"E621\"]', '{{}}', {NOW}, 1);
                "))?;
                Ok(c.query_row(WAITING_BY_CAUSE, [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
                })?)
            })
            .await
            .unwrap();
    assert_eq!(
        counts,
        (6, 2, 3),
        "total without deleted files, missing files, missing sites"
    );
}

#[tokio::test]
async fn records_of_a_removed_site_wait_uncounted_until_the_site_returns() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let here = "a".repeat(64);
    let away = "c".repeat(64);
    let count = |c: &rusqlite::Connection| {
        c.query_row(WAITING_BY_CAUSE, [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
    };
    let (removed, returned) = database
        .call(move |c| {
            c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.png', 1, {NOW}, '{here}', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
                      ('site', '[\"url:https://e6ai.net\"]', NULL, {NOW}, 1),
                      ('site', '[\"E926\"]', NULL, {NOW}, 1),
                      ('tag', '[\"{here}\",\"wolf\",\"url:https://e6ai.net\"]', '{{}}', {NOW}, 0),
                      ('relation', '[\"{here}\",\"url:https://e6ai.net\",\"1\"]', '{{}}', {NOW}, 0),
                      ('favorite', '[\"url:https://e6ai.net\",\"1\"]', '{{\"sha256\":\"{here}\"}}', {NOW}, 0),
                      ('favorite', '[\"url:https://e6ai.net\",\"2\"]', NULL, {NOW}, 0),
                      ('read_post', '[\"url:https://e6ai.net\",\"1\"]', '{{}}', {NOW}, 0),
                      ('tag', '[\"{away}\",\"wolf\",\"E926\"]', '{{}}', {NOW}, 0),
                      ('read_post', '[\"url:https://never.example\",\"1\"]', '{{}}', {NOW}, 0);
                "))?;
            let removed = count(c)?;
            c.execute_batch(&format!("
                    INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
                      VALUES ('s', '{OWNER_ID}', 'e6ai', 'e621', 'https://e6ai.net', 0, 1, 0, {NOW}, {NOW});
                "))?;
            Ok((removed, count(c)?))
        })
        .await
        .unwrap();
    assert_eq!(
        removed,
        (2, 1, 1),
        "only the missing file and the site never seen here"
    );
    assert_eq!(returned, (7, 1, 5), "the site's records count again");
}

#[tokio::test]
async fn a_file_not_added_to_the_library_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let left = dir.path().join("half.jpg");
    std::fs::write(&left, "half an upload").unwrap();
    discard(&left).await;
    assert!(!left.exists());
    // Already gone: only logged.
    discard(&left).await;
}

#[test]
fn upload_names_cannot_leave_the_folder() {
    assert_eq!(
        upload_name(Some("../../etc/passwd.jpg")).as_deref(),
        Some("passwd.jpg")
    );
    assert_eq!(upload_name(Some("..")), None);
    assert_eq!(upload_name(Some("  ")), None);
}

#[tokio::test]
async fn a_taken_name_gets_a_number_and_a_long_one_is_shortened_to_fit() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    library::scan(&database).await.unwrap();
    let root = database.library().root.clone();
    let long = format!("{}a.txt", "é".repeat(125));
    assert_eq!(long.len(), MAX_NAME_BYTES);
    std::fs::write(root.join("Video.mov"), "already here").unwrap();
    std::fs::write(root.join(&long), "already here").unwrap();

    let (_, name, _) = create_free(&root, "Video.mov").await.unwrap();
    assert_eq!(name, "Video (2).mov");
    let (_, name, _) = create_free(&root, "Video.mov").await.unwrap();
    assert_eq!(name, "Video (3).mov");
    let (_, name, path) = create_free(&root, &long).await.unwrap();
    assert!(
        name.len() <= MAX_NAME_BYTES && name.ends_with(" (2).txt"),
        "{name}"
    );
    assert!(path.is_file());
    assert_eq!(
        std::fs::read_to_string(root.join("Video.mov")).unwrap(),
        "already here"
    );
    // Past the file system's limit, the first try already fits: it used to fail the whole upload.
    let too_long = format!("{}.jpg", "日".repeat(100));
    let (_, name, path) = create_free(&root, &too_long).await.unwrap();
    assert!(
        name.len() <= MAX_NAME_BYTES && name.ends_with("日.jpg"),
        "{name}"
    );
    assert!(path.is_file());
}

#[tokio::test]
async fn dropped_folders_and_unsupported_files_are_refused_without_copying() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(outside.join("album.png")).unwrap();
    std::fs::write(outside.join("notes.txt"), "hi").unwrap();
    let paths = vec![outside.join("album.png"), outside.join("notes.txt")];
    assert!(
        import_paths(&database, paths.clone()).await.is_err(),
        "no folder rows before the first scan"
    );
    library::scan(&database).await.unwrap();
    let result = import_paths(&database, paths).await.unwrap();
    assert_eq!(result["uploaded"], json!([]));
    let reasons: Vec<_> = result["rejected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        [
            "Only files can be added, not folders",
            "Unsupported file type"
        ]
    );
    assert!(!database.library().root.join("album.png").exists());
    assert!(!database.library().root.join("notes.txt").exists());
}

#[tokio::test]
async fn opening_a_file_asks_e621_for_each_thing_once() {
    use axum::{extract::Request, response::IntoResponse, routing::any, Router};
    use std::sync::{Arc, Mutex};
    let post = |id: u32, parent: Option<u32>, children: bool| {
        json!({"id": id, "description": "Fake text", "pools": [3],
                   "file": {"url": format!("https://cdn.example.com/{id}.jpg"), "width": 10, "height": 10, "ext": "jpg"},
                   "preview": {"url": format!("https://cdn.example.com/{id}.jpg")}, "score": {"total": 1}, "tags": {"general": ["x"]},
                   "relationships": {"parent_id": parent, "has_children": children}})
    };
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    let app = Router::new().fallback(any(move |request: Request| {
        let log = log.clone();
        async move {
            let path = request.uri().path().to_owned();
            let query = request.uri().query().unwrap_or("").to_owned();
            log.lock().unwrap().push(format!("{path}?{query}"));
            // Long enough for the three requests of a detail view to overlap, as they do in the app.
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            match path.as_str() {
                "/posts/101.json" => {
                    axum::Json(json!({"post": post(101, Some(100), false)})).into_response()
                }
                "/pools/3.json" => {
                    axum::Json(json!({"id": 3, "name": "Comic", "post_ids": [100, 101]}))
                        .into_response()
                }
                _ => {
                    let mut posts = vec![post(101, Some(100), false)];
                    if query.contains("id%3A100") {
                        posts.insert(0, post(100, None, true));
                    }
                    axum::Json(json!({"posts": posts})).into_response()
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let sites = vec![crate::boorus::Site {
        id: "e621-test".into(),
        name: "e621".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    }];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    let (text, group, pools) = tokio::join!(
        file_source_text(&database, "f".into(), &sites, &transport),
        related_posts(&database, "f".into(), &sites, &transport),
        file_pools(&database, "f".into(), &sites, &transport),
    );
    let read = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    assert_eq!(
        read(text.unwrap()).await["sources"][0]["description"],
        "Fake text"
    );
    assert_eq!(read(group.unwrap()).await["posts"][0]["remoteId"], "100");
    let relation = database
        .call(|c| {
            Ok(c.query_row(
                "SELECT source, remote_id, parent_id FROM file_post_relations WHERE file_id = 'f'",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?)
        })
        .await
        .unwrap();
    assert_eq!(relation, ("e621-test".into(), "101".into(), "100".into()));
    assert_eq!(read(pools.unwrap()).await["pools"][0]["position"], 2);
    let asked = asked.lock().unwrap();
    assert_eq!(
        asked.len(),
        3,
        "one post read, one group search, one pool: {asked:?}"
    );
    server.abort();
}

#[tokio::test]
async fn a_file_saved_from_a_post_with_a_parent_lists_the_whole_group() {
    use axum::{extract::Request, response::IntoResponse, routing::any, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let post = |id: u32, parent: Option<u32>, children: bool| {
        json!({"id": id, "file": {"url": format!("https://cdn.example.com/{id}.jpg"), "width": 10, "height": 10, "ext": "jpg"},
                   "preview": {"url": format!("https://cdn.example.com/{id}.jpg")}, "score": {"total": 1}, "tags": {"general": ["x"]},
                   "relationships": {"parent_id": parent, "has_children": children}})
    };
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = requests.clone();
    let app = Router::new().fallback(any(move |request: Request| async move {
        counted.fetch_add(1, Ordering::SeqCst);
        if request.uri().path() == "/posts/101.json" {
            return axum::Json(json!({"post": post(101, Some(100), false)})).into_response();
        }
        let query = request.uri().query().unwrap_or("").to_owned();
        let posts = if query.contains("parent%3A100") || query.contains("parent:100") {
            vec![
                post(100, None, true),
                post(101, Some(100), false),
                post(102, Some(100), false),
            ]
        } else {
            vec![]
        };
        axum::Json(json!({"posts": posts})).into_response()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let sites = vec![crate::boorus::Site {
        id: "e621-test".into(),
        name: "e621".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    }];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    let ask = |id: &'static str| {
        let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
        async move {
            let response = related_posts(&database, id.into(), &sites, &transport)
                .await
                .unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            ((), serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    let (_, body) = ask("f").await;
    let ids: Vec<_> = body["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["remoteId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["100", "101", "102"],
        "the parent comes first, then its children"
    );
    assert_eq!(body["posts"][1]["isCurrent"], true);
    assert_eq!(body["posts"][0]["isParent"], true);
    assert_eq!(body["posts"][2]["libraryFileId"], Value::Null);

    // The strip is asked again on every open, so a post saved since shows as saved, and the
    // site is not asked again within the day.
    database
        .call(|c| {
            c.execute_batch(&format!("
                INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                  VALUES ('sibling', 'd', '/library/c.jpg', 1, {NOW}, 'sha3', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                  VALUES ('{OWNER_ID}', 'e621-test', '102', '/library/c.jpg', 'https://e621.net/posts/102', {NOW}, {NOW});"))?;
            Ok(())
        })
        .await
        .unwrap();
    let before = requests.load(Ordering::SeqCst);
    let (_, body) = ask("f").await;
    assert_eq!(body["posts"][2]["libraryFileId"], "sibling");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        before,
        "the second open is answered from the copy"
    );
    let (_, body) = ask("lonely").await;
    assert_eq!(
        body["posts"],
        json!([]),
        "a file saved from no post has no group"
    );
    server.abort();
}

#[tokio::test]
async fn a_file_saved_from_a_post_in_a_pool_lists_the_pool_and_its_neighbours() {
    use axum::{extract::Request, response::IntoResponse, routing::any, Router};
    let app = Router::new().fallback(any(move |request: Request| async move {
            if request.uri().path() == "/pools/3.json" {
                return axum::Json(json!({"id": 3, "name": "My_comic", "post_ids": [100, 101, 102]})).into_response();
            }
            if request.uri().path() == "/posts/101.json" {
                return axum::Json(json!({"post": {"id": 101, "file": {"url": "https://cdn.example.com/101.jpg", "width": 10, "height": 10, "ext": "jpg"},
                    "preview": {"url": "https://cdn.example.com/101.jpg"}, "score": {"total": 1}, "tags": {"general": ["x"]},
                    "pools": [3], "relationships": {"parent_id": null, "has_children": false}}})).into_response();
            }
            axum::Json(json!({"posts": []})).into_response()
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let sites = vec![crate::boorus::Site {
        id: "e621-test".into(),
        name: "e621".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    }];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    let ask = |id: &'static str| {
        let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
        async move {
            let response = file_pools(&database, id.into(), &sites, &transport)
                .await
                .unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let body = ask("f").await;
    let pool = &body["pools"][0];
    assert_eq!(pool["name"], "My comic");
    assert_eq!(pool["position"], 2);
    assert_eq!(pool["postCount"], 3);
    assert_eq!(pool["prevId"], "100");
    assert_eq!(pool["nextId"], "102");
    assert_eq!(
        ask("lonely").await["pools"],
        json!([]),
        "a file saved from no post is in no pool"
    );
    server.abort();
}

#[tokio::test]
async fn opening_a_file_asks_a_turned_off_site_for_no_group_or_pool() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let app = Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async { Json(json!({"posts": []})) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'off', '101', '/library/a.jpg', 'x', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let sites = [crate::boorus::Site {
        id: "off".into(),
        name: "Off".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: false,
        public: Value::Null,
    }];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    for response in [
        related_posts(&database, "f".into(), &sites, &transport).await,
        file_pools(&database, "f".into(), &sites, &transport).await,
    ] {
        assert_eq!(response.unwrap().status(), StatusCode::OK);
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    server.abort();
}

#[tokio::test]
async fn a_file_shows_the_text_of_the_posts_it_was_saved_from() {
    use axum::{extract::Request, http::StatusCode, response::IntoResponse, routing::any, Router};
    let app = Router::new().fallback(any(|request: Request| async move {
        match request.uri().path() {
            "/posts/101.json" => {
                axum::Json(json!({"post": {"description": "[b]Fake text[/b]"}})).into_response()
            }
            "/posts/102.json" => axum::Json(json!({"post": {"description": ""}})).into_response(),
            "/posts/103.json" => StatusCode::NOT_FOUND.into_response(),
            "/secret.json" => {
                axum::Json(json!({"post": {"description": "Not for this file"}})).into_response()
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('text', 'd', '/library/a.jpg', 1, {NOW}, 'sha1', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('blank', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('down', 'd', '/library/c.jpg', 1, {NOW}, 'sha3', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('off', 'd', '/library/d.jpg', 1, {NOW}, 'sha4', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/e.jpg', 1, {NOW}, 'sha5', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('gone', 'd', '/library/f.jpg', 1, {NOW}, 'sha6', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('forged', 'd', '/library/g.jpg', 1, {NOW}, 'sha7', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at) VALUES
                      ('{OWNER_ID}', 'on', '999', '/library/a.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '101', '/library/a.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '102', '/library/b.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '998', '/library/c.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'disabled', '101', '/library/d.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '103', '/library/f.jpg', 'x', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'on', '../secret', '/library/g.jpg', 'x', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let site = |id: &str, enabled| crate::boorus::Site {
        id: id.into(),
        name: "Booru".into(),
        engine: "e621".into(),
        base: base.clone(),
        username: None,
        key: None,
        cookie: None,
        enabled,
        public: Value::Null,
    };
    let sites = vec![site("on", true), site("disabled", false)];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    let ask = |id: &'static str| {
        let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
        async move { file_source_text(&database, id.into(), &sites, &transport).await }
    };
    let body = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    assert_eq!(
        body(ask("text").await.unwrap()).await["sources"],
        json!([{
            "siteName": "Booru",
            "sourceUrl": format!("{base}/posts/101"),
            "title": null,
            "description": "**Fake text**"
        }]),
        "a booru that fails does not hide the text another post has"
    );
    for id in ["blank", "off", "lonely", "gone"] {
        assert_eq!(
            body(ask(id).await.unwrap()).await["sources"],
            json!([]),
            "{id} has no text to show"
        );
    }
    assert!(ask("down").await.is_err(), "no answer is not an empty text");
    assert!(
        ask("forged").await.is_err(),
        "an id from the sync folder must not choose the address"
    );
    assert_eq!(
        ask("missing").await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    server.abort();
}

#[tokio::test]
async fn a_file_lists_the_comments_of_the_post_it_was_saved_from() {
    use axum::{response::IntoResponse, routing::any, Router};
    let app = Router::new().fallback(any(|| async {
        axum::Json(
            json!([{"id": 4, "creator_name": "fan", "body": "[b]nice[/b]", "score": 2,
                "created_at": "2026-01-01T00:00:00Z"}]),
        )
        .into_response()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let sites = vec![crate::boorus::Site {
        id: "e621-test".into(),
        name: "e621".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    }];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    let ask = |id: &'static str| {
        let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
        async move {
            let response = file_comments(&database, id.into(), &sites, &transport)
                .await
                .unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    let body = ask("f").await;
    assert_eq!(body["supported"], true);
    assert_eq!(body["sources"][0]["siteName"], "e621");
    assert_eq!(body["sources"][0]["comments"][0]["author"], "fan");
    assert_eq!(body["sources"][0]["comments"][0]["body"], "**nice**");
    assert_eq!(ask("lonely").await["supported"], false);
    server.abort();
}

#[tokio::test]
async fn a_file_saved_from_several_posts_lists_comments_by_site() {
    use axum::{http::StatusCode, http::Uri, response::IntoResponse, routing::any, Router};
    // The post id says what the mock answers: 1xx has a comment, 2xx none, 3xx is an error.
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = asked.clone();
    let app = Router::new().fallback(any(move |uri: Uri| {
        let seen = seen.clone();
        async move {
            let post = uri
                .query()
                .unwrap_or_default()
                .rsplit("post_id%5D=")
                .next()
                .unwrap_or_default();
            let post = post.split('&').next().unwrap_or_default().to_owned();
            seen.lock().unwrap().push(post.clone());
            match post.as_bytes().first() {
                Some(b'1') => axum::Json(
                    json!([{"id": 1, "creator_name": format!("fan of {post}"), "body": "hi"}]),
                )
                .into_response(),
                Some(b'2') => axum::Json(json!([])).into_response(),
                _ => StatusCode::FORBIDDEN.into_response(),
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at) VALUES
                      ('both', 'd', '/library/a.jpg', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('first-empty', 'd', '/library/b.jpg', 1, {NOW}, 'b', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('one-down', 'd', '/library/c.jpg', 1, {NOW}, 'c', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('empty-and-down', 'd', '/library/d.jpg', 1, {NOW}, 'd', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                      ('turned-off', 'd', '/library/e.jpg', 1, {NOW}, 'e', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at) VALUES
                      ('{OWNER_ID}', 'one', '101', '/library/a.jpg', 'https://a.test/1', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '102', '/library/a.jpg', 'https://a.test/2', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'one', '201', '/library/b.jpg', 'https://a.test/3', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '103', '/library/b.jpg', 'https://a.test/4', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'one', '104', '/library/c.jpg', 'https://a.test/5', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '301', '/library/c.jpg', 'https://a.test/6', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'one', '202', '/library/d.jpg', 'https://a.test/7', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'two', '302', '/library/d.jpg', 'https://a.test/8', {NOW}, {NOW}),
                      ('{OWNER_ID}', 'off', '105', '/library/e.jpg', 'https://a.test/9', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let site = |id: &str, enabled: bool| crate::boorus::Site {
        id: id.into(),
        name: id.into(),
        engine: "e621".into(),
        base: base.clone(),
        username: None,
        key: None,
        cookie: None,
        enabled,
        public: Value::Null,
    };
    let sites = vec![site("one", true), site("two", true), site("off", false)];
    let transport = crate::booru_http::Transport {
        allow_loopback: true,
    };
    let ask = |id: &'static str| {
        let (database, sites, transport) = (database.clone(), sites.clone(), transport.clone());
        async move {
            let response = file_comments(&database, id.into(), &sites, &transport).await?;
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            Ok::<Value, Error>(serde_json::from_slice(&bytes).unwrap())
        }
    };
    let names = |body: &Value| -> Vec<String> {
        body["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|source| source["siteName"].as_str().unwrap().to_owned())
            .collect()
    };

    let both = ask("both").await.unwrap();
    assert_eq!(names(&both), ["one", "two"]);
    assert_eq!(both["sources"][1]["comments"][0]["author"], "fan of 102");
    assert!(both["sources"][1]["sourceUrl"]
        .as_str()
        .unwrap()
        .ends_with("/posts/102"));
    assert_eq!(names(&ask("first-empty").await.unwrap()), ["two"]);
    assert_eq!(names(&ask("one-down").await.unwrap()), ["one"]);
    assert!(ask("empty-and-down").await.is_err());
    assert_eq!(ask("turned-off").await.unwrap()["supported"], false);
    assert!(!asked.lock().unwrap().iter().any(|post| post == "105"));
    server.abort();
}

#[tokio::test]
async fn a_file_saved_from_a_post_reports_the_site_info_stored_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO active_library_folders (id) VALUES ('d');
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('f', 'd', '/library/a.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                             ('lonely', 'd', '/library/b.jpg', 1, {NOW}, 'sha2', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                    INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, site_info, created_at, updated_at)
                      VALUES ('{OWNER_ID}', 'e621-test', '101', '/library/a.jpg', 'https://e621.net/posts/101',
                              '{{\"engine\":\"e621\",\"score\":22,\"rating\":\"e\"}}', {NOW}, {NOW});"))?;
                Ok(())
            })
            .await
            .unwrap();
    let ask = |id: &'static str| {
        let database = database.clone();
        async move {
            let response = site_info(State(database), Path(id.into())).await.unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        }
    };
    assert_eq!(ask("f").await["info"]["score"], 22);
    assert_eq!(ask("f").await["info"]["rating"], "e");
    assert_eq!(ask("lonely").await["info"], Value::Null);
}
#[test]
fn a_listing_takes_a_checked_page_window() {
    let query = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<HashMap<_, _>>()
    };
    assert_eq!(page_window(&query(&[])).unwrap(), (None, None));
    assert_eq!(
        page_window(&query(&[("limit", "5"), ("offset", "10")])).unwrap(),
        (Some(5), Some(10))
    );
    for bad in [[("limit", "0")], [("limit", "x")], [("offset", "-1")]] {
        assert!(page_window(&query(&bad)).is_err(), "{bad:?}");
    }
    assert!(page_window(&query(&[("limit", &(MAX_PAGE + 1).to_string())])).is_err());
}
#[test]
fn a_listing_filters_by_known_kinds_and_sorts_by_known_orders() {
    let query = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<HashMap<_, _>>()
    };
    let (mut conditions, mut values) = (Vec::new(), Vec::new());
    narrow_files(
        &query(&[
            ("fileId", "a"),
            ("folderId", "b"),
            ("mediaType", "VIDEO"),
            ("location", "LOCAL"),
        ]),
        &mut conditions,
        &mut values,
    )
    .unwrap();
    assert_eq!(
        conditions,
        [
            "f.id = ?",
            "f.folder_id = ?",
            "f.media_type = ?",
            "f.location_type = ?"
        ]
    );
    assert_eq!(values.len(), 4);
    for bad in [[("mediaType", "AUDIO")], [("location", "CLOUD")]] {
        assert!(narrow_files(&query(&bad), &mut Vec::new(), &mut Vec::new()).is_err());
    }
    assert!(
        list_order(&query(&[("sort", "random"), ("seed", "abc")]))
            .unwrap()
            .1
            .len()
            == 7
    );
    assert_eq!(
        list_order(&query(&[("sort", "random"), ("seed", " ")])).unwrap(),
        ("RANDOM()", vec![])
    );
    assert!(list_order(&query(&[("sort", "name")])).is_err());
}
