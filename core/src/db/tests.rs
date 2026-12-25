use super::*;

#[tokio::test]
async fn a_slow_read_does_not_hold_up_other_requests() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let (finish, finished) = std::sync::mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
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
    tokio::time::timeout(Duration::from_secs(5), db.call(|_| Ok(())))
        .await
        .expect("a request waited for the slow read")
        .unwrap();
    finish.send(()).unwrap();
    slow.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_read_sees_the_library_folders() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
        c.execute_batch(
            "INSERT INTO folders (id, path, type, created_at, updated_at, status, user_id)
                 VALUES ('here', '/here', 'LOCAL', '', '', 'ACTIVE', 'device-owner');
                 INSERT INTO active_library_folders (id) VALUES ('here');",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let ids: i64 = db
        .read(|c| Ok(c.query_row("SELECT count(*) FROM library_folders", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(ids, 1);
}

#[test]
fn migrations_are_atomic_and_detect_changed_sql() {
    let mut connection = Connection::open_in_memory().unwrap();
    assert!(migrate(
        &mut connection,
        &[
            ("a", "CREATE TABLE example (id INTEGER);"),
            ("b", "invalid SQL;")
        ]
    )
    .is_err());
    assert!(connection.prepare("SELECT * FROM example").is_err());
    migrate(
        &mut connection,
        &[("a", "CREATE TABLE example (id INTEGER);")],
    )
    .unwrap();
    migrate(
        &mut connection,
        &[("a", "CREATE TABLE example (id INTEGER);")],
    )
    .unwrap();
    assert!(migrate(&mut connection, &[("a", "CREATE TABLE example (id TEXT);")]).is_err());
}

#[test]
fn removed_favorites_keep_their_time_and_tell_a_return_from_a_leftover_link() {
    let position = MIGRATIONS
        .iter()
        .position(|(name, _)| name.starts_with("0043_"))
        .unwrap();
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&mut connection, &MIGRATIONS[..position]).unwrap();
    connection.execute_batch("
            INSERT INTO users (id, username, password_hash, library_root, created_at, updated_at) VALUES ('u', 'u', '', '/', '', '');
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
              VALUES ('site', 'u', 'e621', 'e621', 'https://e621.net', 1, 'E621', 1, 0, '', '');
            INSERT INTO declined_favorites (user_id, site_id, remote_id, declined_at) VALUES
              ('u', 'site', '1', '2026-02-01'), ('u', 'site', '2', '2026-02-01'), ('u', 'site', '3', '2026-02-01');
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
              ('u', 'E621', '2', '/2.png', '2026-01-01', '2026-03-01'), ('u', 'E621', '3', '/3.png', '2026-03-01', '2026-03-01');
        ").unwrap();
    migrate(&mut connection, MIGRATIONS).unwrap();
    let choices: String = connection
        .query_row(
            "SELECT group_concat(remote_id || ' ' || choice || ' ' || changed_at, ', ')
                 FROM (SELECT * FROM favorite_choices ORDER BY remote_id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        choices,
        "1 removed 2026-02-01, 2 removed 2026-02-01, 3 refavorited 2026-02-01"
    );
}

#[test]
fn files_downloaded_for_an_older_favorite_move_back_to_its_date() {
    let position = MIGRATIONS
        .iter()
        .position(|(name, _)| name.starts_with("0044_"))
        .unwrap();
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&mut connection, &MIGRATIONS[..position]).unwrap();
    // late: downloaded long after its favorite; copy: the same content elsewhere; raised: added
    // again on purpose; early: in the Library before it was favorited; plain: no favorite; odd: a
    // favorite date in another form, which would sort wrongly and fail to sync.
    connection.execute_batch("
            INSERT INTO folders (id, path, type, created_at, updated_at, status) VALUES ('f', '/', 'LOCAL', '', '', 'ACTIVE');
            INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, gallery_at, raised_at, created_at, updated_at) VALUES
              ('late', 'f', 'LOCAL', '/late.png', 1, '', 'a', 'IMAGE', '2026-11-19T00:00:00.000Z', NULL, '', ''),
              ('copy', 'f', 'LOCAL', '/copy.png', 1, '', 'a', 'IMAGE', '2026-11-20T00:00:00.000Z', NULL, '', ''),
              ('raised', 'f', 'LOCAL', '/raised.png', 1, '', 'b', 'IMAGE', '2026-11-19T00:00:00.000Z', '2026-11-19T00:00:00.000Z', '', ''),
              ('early', 'f', 'LOCAL', '/early.png', 1, '', 'c', 'IMAGE', '2026-01-01T00:00:00.000Z', NULL, '', ''),
              ('plain', 'f', 'LOCAL', '/plain.png', 1, '', 'd', 'IMAGE', '2026-11-19T00:00:00.000Z', NULL, '', ''),
              ('odd', 'f', 'LOCAL', '/odd.png', 1, '', 'e', 'IMAGE', '2026-11-19T00:00:00.000Z', NULL, '', '');
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
              ('u', 'E621', '1', '/late.png', '2026-03-30T00:00:00.000Z', ''), ('u', 'DANBOORU', '1', '/late.png', '2026-05-01T00:00:00.000Z', ''),
              ('u', 'E621', '2', '/raised.png', '2026-03-30T00:00:00.000Z', ''), ('u', 'E621', '3', '/early.png', '2026-03-30T00:00:00.000Z', ''),
              ('u', 'E621', '4', '/odd.png', '2026-03-30 00:00:00', '');
        ").unwrap();
    migrate(&mut connection, MIGRATIONS).unwrap();
    let dates: String = connection
        .query_row(
            "SELECT group_concat(id || ' ' || gallery_at, ', ') FROM (SELECT * FROM files ORDER BY id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        dates,
        [
            "copy 2026-03-30",
            "early 2026-01-01",
            "late 2026-03-30",
            "odd 2026-11-19",
            "plain 2026-11-19",
            "raised 2026-11-19"
        ]
        .map(|d| format!("{d}T00:00:00.000Z"))
        .join(", ")
    );
}

#[test]
fn tags_from_far_fluffle_matches_are_removed_unless_a_trusted_match_backs_them() {
    let position = MIGRATIONS
        .iter()
        .position(|(name, _)| name.starts_with("0025_"))
        .unwrap();
    let (before, repair) = MIGRATIONS.split_at(position);
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&mut connection, before).unwrap();
    connection
            .execute(
                "INSERT INTO folders (id, path, type, created_at, updated_at, status) VALUES ('f', '/', 'LOCAL', '', '', 'ACTIVE')",
                [],
            )
            .unwrap();
    for id in ["far", "close", "backed"] {
        connection
                .execute(
                    "INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, created_at, updated_at)
                     VALUES (?1, 'f', 'LOCAL', ?1, 1, '', '', 'IMAGE', '', '')",
                    [id],
                )
                .unwrap();
    }
    let run = |file: &str, provider: &str, results: &str| {
        connection
                .execute(
                    "INSERT INTO provider_runs (id, file_id, provider, status, cached_hit, results, created_at)
                     VALUES (?1, ?2, ?3, 'COMPLETED', 0, ?4, '')",
                    params![format!("{file}{provider}"), file, provider, results],
                )
                .unwrap();
    };
    let far = r#"[{"sourceUrl":"https://e621.net/posts/9","score":100.0,"distance":0.97}]"#;
    run("far", "FLUFFLE", far);
    run(
        "close",
        "FLUFFLE",
        r#"[{"sourceUrl":"https://e621.net/posts/9","score":100.0,"distance":0.01}]"#,
    );
    run("backed", "FLUFFLE", far);
    run(
        "backed",
        "SAUCENAO",
        r#"[{"sourceUrl":"https://e621.net/posts/9","score":96.0}]"#,
    );
    for id in ["far", "close", "backed"] {
        for (tag, source, url) in [
            ("undertale", "E621", Some("https://e621.net/posts/9")),
            ("text", "WD14", None),
        ] {
            connection
                    .execute(
                        "INSERT INTO file_tags (file_id, tag, category, source, source_url, created_at, updated_at)
                         VALUES (?1, ?2, 'general', ?3, ?4, '', '')",
                        params![id, tag, source, url],
                    )
                    .unwrap();
        }
        connection
                .execute(
                    "INSERT INTO file_post_relations (file_id, source, remote_id, has_children, updated_at) VALUES (?1, 'E621', '9', 0, '')",
                    [id],
                )
                .unwrap();
    }

    migrate(&mut connection, MIGRATIONS).unwrap();
    assert!(!repair.is_empty());

    let tags = |id: &str| -> Vec<String> {
        let mut statement = connection
            .prepare("SELECT tag FROM file_tags WHERE file_id = ?1 ORDER BY tag")
            .unwrap();
        statement
            .query_map([id], |row| row.get(0))
            .unwrap()
            .map(|tag| tag.unwrap())
            .collect()
    };
    let relations = |id: &str| -> i64 {
        connection
            .query_row(
                "SELECT COUNT(*) FROM file_post_relations WHERE file_id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(tags("far"), vec!["text"]);
    assert_eq!(relations("far"), 0);
    assert_eq!(tags("close"), vec!["text", "undertale"]);
    assert_eq!(relations("close"), 1);
    assert_eq!(tags("backed"), vec!["text", "undertale"]);
    assert_eq!(relations("backed"), 1);
}

#[test]
fn favorites_compared_as_not_better_are_compared_again() {
    let position = MIGRATIONS
        .iter()
        .position(|(name, _)| name.starts_with("0048_"))
        .unwrap();
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&mut connection, &MIGRATIONS[..position]).unwrap();
    // fav: a favorite recorded as not better; failed: a favorite with another outcome; found: a
    // post found by tagging, not a favorite.
    connection.execute_batch("
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
              ('u', 'E621', 'fav', '/a.png', '', ''), ('u', 'E621', 'failed', '/b.png', '', '');
            INSERT INTO quality_checks (sha256, provider, remote_id, checked_at, outcome) VALUES
              ('a', 'E621', 'fav', '', 'not-better'), ('b', 'E621', 'failed', '', 'failed'),
              ('c', 'E621', 'found', '', 'not-better');
        ").unwrap();
    migrate(&mut connection, MIGRATIONS).unwrap();
    let left: String = connection
        .query_row(
            "SELECT group_concat(remote_id, ', ') FROM (SELECT remote_id FROM quality_checks ORDER BY remote_id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, "failed, found");
}

#[test]
fn source_retry_upgrades_preserve_both_preview_libraries() {
    let index = MIGRATIONS
        .iter()
        .position(|(name, _)| *name == "0052_source_retries.sql")
        .unwrap();
    let (name, sql) = MIGRATIONS[index];
    let trigger = MIGRATIONS[index + 1]
        .1
        .replace("CREATE TRIGGER IF NOT EXISTS", "CREATE TRIGGER");
    let combined = format!("{sql}\n{trigger}");
    for preview in [sql, combined.as_str()] {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c, &MIGRATIONS[..index]).unwrap();
        migrate(&mut c, &[(name, preview)]).unwrap();
        let stored = |c: &Connection| {
            c.query_row(
                "SELECT hash FROM __drizzle_migrations WHERE name=?1",
                [name],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
        };
        let hash = stored(&c);
        migrate(&mut c, MIGRATIONS).unwrap();
        migrate(&mut c, MIGRATIONS).unwrap();
        assert_eq!(stored(&c), hash);
        let triggers = c
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='trigger'
             AND name='reset_replaced_source_searches'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(triggers, 1);
        assert!(migrate(&mut c, &[(name, &format!("{sql} -- changed"))]).is_err());
    }
    let mut c = Connection::open_in_memory().unwrap();
    migrate(&mut c, &MIGRATIONS[..index]).unwrap();
    migrate(&mut c, &[(name, &format!("{sql} -- unknown"))]).unwrap();
    assert!(matches!(
        migrate(&mut c, MIGRATIONS),
        Err(Error::Storage(message)) if message == format!("migration checksum mismatch: {name}")
    ));
}
