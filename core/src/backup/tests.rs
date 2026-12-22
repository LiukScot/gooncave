use super::*;
use crate::library::NOW;

#[tokio::test]
async fn an_old_server_account_moves_with_its_votes_sites_and_keys() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("data.db");
    let mut c = Connection::open(&old).unwrap();
    migrate_reference(&mut c).unwrap();
    c.execute_batch(&format!("
            INSERT INTO users (id, username, password_hash, library_root, created_at, updated_at) VALUES
              ('u-me', 'Me', 'x', '/srv/me', {NOW}, {NOW}), ('u-other', 'other', 'x', '/srv/other', {NOW}, {NOW});
            INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES
              ('d-me', 'u-me', '/srv/me', 'LOCAL', {NOW}, {NOW}, 'READY'),
              ('d-other', 'u-other', '/srv/other', 'LOCAL', {NOW}, {NOW}, 'READY');
            INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, duration_ms, created_at, updated_at) VALUES
              ('f-me', 'd-me', 'LOCAL', 'a.webm', 1, {NOW}, 'cafe', 'video', 1234.6, {NOW}, {NOW}),
              ('f-other', 'd-other', 'LOCAL', 'b.png', 1, {NOW}, 'beef', 'image', NULL, {NOW}, {NOW});
            INSERT INTO file_votes (file_id, score, last_vote_at) VALUES ('f-me', 1, {NOW}), ('f-other', -1, {NOW});
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, api_key, is_preset, preset_key, enabled, sort_order, created_at, updated_at) VALUES
              ('s-me', 'u-me', 'e621', 'e621', 'https://e621.net', 'my-key', 1, 'e621', 1, 0, {NOW}, {NOW}),
              ('s-other', 'u-other', 'Other', 'danbooru', 'https://other.example', 'their-key', 0, NULL, 1, 1, {NOW}, {NOW});
            INSERT INTO favorite_choices (user_id, site_id, remote_id, choice, changed_at) VALUES
              ('u-me', 's-me', '7', 'removed', {NOW}), ('u-other', 's-other', '8', 'removed', {NOW});
        ")).unwrap();
    drop(c);

    let (records, credentials) = read_old(&old, "me").unwrap();
    let keys: Vec<String> = records
        .keys()
        .map(|(kind, key)| format!("{kind} {key}"))
        .collect();
    assert!(keys.contains(&r#"vote ["cafe"]"#.to_owned()), "{keys:?}");
    assert!(
        keys.contains(&r#"favorite_choice ["e621","7"]"#.to_owned()),
        "{keys:?}"
    );
    // Old servers stored some video durations as REAL.
    let file: Value =
        serde_json::from_str(&records[&("file".to_owned(), r#"["cafe"]"#.to_owned())]).unwrap();
    assert_eq!(file["durationMs"], 1235);
    assert!(
        !keys
            .iter()
            .any(|k| k.contains("beef") || k.contains("other.example")),
        "{keys:?}"
    );
    assert_eq!(
        credentials,
        [(
            "e621".to_owned(),
            "https://e621.net".to_owned(),
            "e621".to_owned(),
            None,
            Some("my-key".to_owned()),
            None
        )]
    );
    let mut moved = credentials.clone();
    moved[0].1 = "https://elsewhere.example".to_owned();

    let here = tempfile::tempdir().unwrap();
    let db = Database::open(&here.path().join("data"), &here.path().join("library")).unwrap();
    let worker = db.clone();
    db.call(move |c| {
        sync::take(c, &worker.sync, records)?;
        keep_credentials(c, &moved)?;
        let untouched: Option<String> = c.query_row(
            "SELECT api_key FROM user_booru_sites WHERE preset_key = 'e621'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(untouched, None, "a key must not reach another address");
        // An answer given without the key must not outlive it.
        c.execute(
            "INSERT INTO site_access (site_id, line, state, checked_at)
             SELECT id, 'read', 'missing', 0 FROM user_booru_sites WHERE preset_key = 'e621'",
            [],
        )?;
        let before = "2000-01-01T00:00:00.000Z";
        c.execute(
            "UPDATE user_booru_sites SET updated_at = ?1 WHERE preset_key = 'e621'",
            [before],
        )?;
        keep_credentials(c, &credentials)?;
        let (answers, after): (i64, String) = c.query_row(
            "SELECT (SELECT count(*) FROM site_access WHERE site_id = s.id), updated_at
             FROM user_booru_sites s WHERE preset_key = 'e621'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(answers, 0, "the old answer must be forgotten");
        assert_ne!(after, before, "an answer in flight must be dropped");
        Ok(())
    })
    .await
    .unwrap();
    let key: Option<String> = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT api_key FROM user_booru_sites WHERE preset_key = 'e621'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(key.as_deref(), Some("my-key"));
}

#[tokio::test]
async fn an_import_waits_for_a_running_sync_cycle() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let file = db.call(|c| sync::backup_file(c)).await.unwrap();
    let mut body =
        b"--x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b.json.gz\"\r\n\r\n"
            .to_vec();
    body.extend(file);
    body.extend(b"\r\n--x--\r\n");
    let import = || {
        routes().with_state(db.clone()).oneshot(
            Request::post("/backup")
                .header("content-type", "multipart/form-data; boundary=x")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
    };

    // A cycle between its read of the folder and its save would overwrite what the import wrote.
    let cycle = db.sync.running.lock().await;
    let during = tokio::time::timeout(std::time::Duration::from_millis(200), import()).await;
    assert!(during.is_err(), "the import ran during a sync cycle");
    drop(cycle);
    assert_eq!(import().await.unwrap().status(), 200);
}

#[test]
fn a_file_that_is_not_a_gooncave_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "hello").unwrap();
    let error = read_old(&path, "me").err().unwrap().to_string();
    assert!(error.contains("not a GoonCave database"), "{error}");
}
