use super::*;
use crate::{booru_http::allows_local_sites, library};
use axum::{extract::Path as UrlPath, routing::get, Router};
use std::{
    collections::HashMap,
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    (dir, db)
}

/// A library with Keep the best quality turned on.
async fn open_on() -> (tempfile::TempDir, Database) {
    let (dir, db) = open();
    db.call(|c| crate::db::write_setting(c, SETTING_KEY, &json!(true)))
        .await
        .unwrap();
    (dir, db)
}

/// Draws one frame of the ffmpeg test source `source` into `path`, in the format its extension
/// names; `extra` adds encoder options.
fn picture(path: &Path, source: &str, extra: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", source, "-frames:v", "1"])
        .args(extra)
        .arg("-y")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A post of the fixture site: its file, as e621 describes it.
struct Post {
    bytes: Vec<u8>,
    width: i64,
    height: i64,
    ext: &'static str,
}

/// An e621-like site serving `posts` by id, counting the files downloaded.
async fn site(db: &Database, posts: HashMap<&'static str, Post>) -> (Site, Arc<AtomicUsize>) {
    let downloads = Arc::new(AtomicUsize::new(0));
    let posts = Arc::new(posts);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (listed, served, counted, address) =
        (posts.clone(), posts, downloads.clone(), base.clone());
    let app = Router::new()
        .route(
            "/posts/{name}",
            get(move |UrlPath(name): UrlPath<String>| {
                let (posts, base) = (listed.clone(), address.clone());
                async move {
                    let id = name.trim_end_matches(".json");
                    let Some(post) = posts.get(id) else {
                        return Err(axum::http::StatusCode::NOT_FOUND);
                    };
                    Ok(axum::Json(json!({"post": {"id": id.parse::<i64>().unwrap(),
                        "file": {"url": format!("{base}/files/{id}.{}", post.ext), "width": post.width,
                                 "height": post.height, "ext": post.ext, "size": post.bytes.len()},
                        "preview": {"url": format!("{base}/files/{id}.{}", post.ext)},
                        "sample": {"url": format!("{base}/files/{id}.{}", post.ext)},
                        "score": {"total": 1}, "tags": {"general": ["from_e621"]}}})))
                }
            }),
        )
        .route(
            "/files/{name}",
            get(move |UrlPath(name): UrlPath<String>| {
                let (posts, counted) = (served.clone(), counted.clone());
                async move {
                    counted.fetch_add(1, Ordering::Relaxed);
                    let id = name.split('.').next().unwrap_or_default().to_owned();
                    posts
                        .get(id.as_str())
                        .map(|p| p.bytes.clone())
                        .ok_or(axum::http::StatusCode::NOT_FOUND)
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let saved = base.clone();
    db.call(move |c| {
        c.execute(
            &format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
             VALUES ('fixture', ?1, 'Fixture', 'e621', ?2, 0, 1, 0, {NOW}, {NOW})"),
            params![OWNER_ID, saved],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let site = boorus::sites(db)
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == "fixture")
        .unwrap();
    (site, downloads)
}

fn transport() -> Transport {
    Transport {
        allow_loopback: true,
    }
}

async fn file(db: &Database, name: &str) -> (String, String) {
    let name = name.to_owned();
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT id, sha256 FROM files WHERE path LIKE '%/' || ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    })
    .await
    .unwrap()
}

/// Gives the file `id` a tag found on the fixture site's post `post`, a tag added by hand and a
/// star.
async fn found_on_fixture(db: &Database, site: &Site, id: &str, post: &str) {
    let (id, url, post, source) = (
        id.to_owned(),
        format!("{}/posts/{post}", site.base),
        post.to_owned(),
        site.id.clone(),
    );
    db.call(move |c| {
        c.execute(
            &format!("INSERT OR IGNORE INTO file_tags (file_id, tag, canonical_tag, category, source, source_url, created_at, updated_at)
             VALUES (?1, 'found_' || ?3, 'found_' || ?3, 'general', ?4, ?2, {NOW}, {NOW}),
                    (?1, 'my_tag', 'my_tag', 'general', 'MANUAL', NULL, {NOW}, {NOW})"),
            params![id, url, post, source],
        )?;
        c.execute(
            "INSERT OR IGNORE INTO file_votes (file_id, score, last_vote_at) VALUES (?1, 3, '2026-01-01T00:00:00.000Z')",
            [id],
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

/// The outcome recorded for each post, by post id.
async fn outcomes(db: &Database) -> Vec<(String, String)> {
    db.call(|c| {
        let mut s =
            c.prepare("SELECT remote_id, outcome FROM quality_checks ORDER BY remote_id, outcome")?;
        let rows = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    })
    .await
    .unwrap()
}

async fn replaced(db: &Database) -> Vec<(String, String)> {
    db.call(|c| {
        let mut s = c.prepare("SELECT old_sha256, new_sha256 FROM file_replacements")?;
        let rows = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    })
    .await
    .unwrap()
}

async fn trashed(db: &Database, sha: &str) -> bool {
    let sha = sha.to_owned();
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM trash WHERE sha256 = ?1)",
            [sha],
            |r| r.get(0),
        )?)
    })
    .await
    .unwrap()
}

/// The tags of the copies of `sha`, as search finds them, and their star.
async fn kept(db: &Database, sha: &str) -> (Vec<String>, Option<i64>) {
    let sha = sha.to_owned();
    db.call(move |c| {
        let mut s = c.prepare(
            "SELECT DISTINCT t.canonical_tag FROM file_tags t JOIN files f ON f.id = t.file_id WHERE f.sha256 = ?1 ORDER BY t.canonical_tag",
        )?;
        let tags = s
            .query_map([&sha], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let star = c
            .query_row(
                "SELECT max(v.score) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.sha256 = ?1",
                [&sha],
                |r| r.get(0),
            )?;
        Ok((tags, star))
    })
    .await
    .unwrap()
}

#[test]
fn more_pixels_win_then_a_lossless_file_then_a_larger_file() {
    let q = |width, height, lossless, bytes| Quality {
        width,
        height,
        lossless,
        bytes,
    };
    assert!(better(
        q(200, 100, false, Some(1)),
        q(100, 100, true, Some(9))
    ));
    assert!(!better(
        q(100, 100, true, Some(9)),
        q(200, 100, false, Some(1))
    ));
    assert!(better(
        q(100, 100, true, Some(1)),
        q(100, 100, false, Some(9))
    ));
    assert!(better(
        q(100, 100, false, Some(9)),
        q(100, 100, false, Some(1))
    ));
    assert!(!better(
        q(100, 100, false, Some(1)),
        q(100, 100, false, Some(1))
    ));
    // A site that does not say how large its file is cannot win on size alone.
    assert!(!better(
        q(100, 100, false, None),
        q(100, 100, false, Some(1))
    ));
}

#[test]
fn a_stored_announcement_reads_back_as_it_was_stored() {
    for bytes in [Some(1234), None] {
        let quality = Quality {
            width: 80,
            height: 60,
            lossless: true,
            bytes,
        };
        assert_eq!(stamped(&stamp(quality)), Some(quality));
    }
    assert_eq!(stamped("80 lossless 1"), None);
}

#[tokio::test]
async fn a_post_of_this_very_file_is_not_better_while_its_original_is_on_another_device() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("one.png"), "testsrc=s=80x60", &[]);
    library::scan(&db).await.unwrap();
    let (id, sha) = file(&db, "one.png").await;
    let bytes = std::fs::metadata(root.join("one.png")).unwrap().len();
    let remote = sha.clone();
    db.call(move |c| {
        // A file known only from sync has no extension in its path.
        c.execute(
            "UPDATE files SET location_type = 'REMOTE', path = sha256 WHERE sha256 = ?1",
            [&remote],
        )?;
        assess(
            c,
            &id,
            "e621",
            "1",
            &json!({"width": 80.0, "height": 60.0, "fileExt": "png", "fileSize": bytes as f64}),
        )
    })
    .await
    .unwrap();

    assert_eq!(
        outcomes(&db).await,
        [("1".to_owned(), "not-better".to_owned())]
    );
}

#[tokio::test]
async fn a_compressed_upload_is_replaced_by_the_original_from_e621() {
    if !allows_local_sites(
        "best_quality::tests::a_compressed_upload_is_replaced_by_the_original_from_e621",
    ) {
        return;
    }
    let (dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(
        &root.join("upload.jpg"),
        "testsrc=s=160x120",
        &["-q:v", "20"],
    );
    picture(&dir.path().join("original.png"), "testsrc=s=160x120", &[]);
    library::scan(&db).await.unwrap();
    let (old_id, old_sha) = file(&db, "upload.jpg").await;
    let (site, _) = site(
        &db,
        HashMap::from([(
            "7",
            Post {
                bytes: std::fs::read(dir.path().join("original.png")).unwrap(),
                width: 160,
                height: 120,
                ext: "png",
            },
        )]),
    )
    .await;
    found_on_fixture(&db, &site, &old_id, "7").await;
    assert_eq!(check(&db, &transport()).await.unwrap(), 1);

    let (new_sha, ..) = replaced(&db)
        .await
        .into_iter()
        .map(|(o, n)| (n, o))
        .next()
        .unwrap();
    assert!(trashed(&db, &old_sha).await, "the upload goes to the trash");
    let (tags, star) = kept(&db, &new_sha).await;
    assert!(tags.contains(&"my_tag".to_owned()), "{tags:?}");
    assert!(tags.contains(&"found_7".to_owned()), "{tags:?}");
    assert_eq!(star, Some(3));
    assert_eq!(kept(&db, &old_sha).await, (Vec::new(), None));
}

#[tokio::test]
async fn a_rule34_copy_is_replaced_by_a_larger_e621_duplicate_and_keeps_its_favorite() {
    if !allows_local_sites("best_quality::tests::a_rule34_copy_is_replaced_by_a_larger_e621_duplicate_and_keeps_its_favorite") {
        return;
    }
    let (dir, db) = open_on().await;
    let root = db.library().root.clone();
    // The same picture at half the size, as a site that shrinks uploads keeps it.
    picture(
        &root.join("rule34.png"),
        "testsrc=s=320x240,scale=160:120",
        &[],
    );
    picture(&dir.path().join("large.png"), "testsrc=s=320x240", &[]);
    library::scan(&db).await.unwrap();
    let (old_id, old_sha) = file(&db, "rule34.png").await;
    db.call(|c| {
        c.execute(
            &format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
             SELECT ?1, 'rule34', '55', path, 'https://rule34.example.org/55', {NOW}, {NOW} FROM files WHERE path LIKE '%/rule34.png'"),
            [OWNER_ID],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let (site, _) = site(
        &db,
        HashMap::from([(
            "9",
            Post {
                bytes: std::fs::read(dir.path().join("large.png")).unwrap(),
                width: 320,
                height: 240,
                ext: "png",
            },
        )]),
    )
    .await;
    found_on_fixture(&db, &site, &old_id, "9").await;

    assert_eq!(check(&db, &transport()).await.unwrap(), 1);

    let (old, new_sha) = replaced(&db).await.remove(0);
    assert_eq!(old, old_sha);
    assert!(trashed(&db, &old_sha).await);
    let favorite_on_new: bool = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM favorite_items fi JOIN files f ON f.path = fi.file_path
                 WHERE fi.provider = 'rule34' AND fi.remote_id = '55' AND f.sha256 = ?1)",
                [new_sha],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert!(favorite_on_new, "the rule34 favorite follows the picture");
}

#[tokio::test]
async fn a_post_that_is_not_better_is_not_downloaded_and_another_picture_is_not_taken() {
    if !allows_local_sites("best_quality::tests::a_post_that_is_not_better_is_not_downloaded_and_another_picture_is_not_taken") {
        return;
    }
    let (dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(&root.join("same.png"), "testsrc=s=160x120", &[]);
    picture(&dir.path().join("other.png"), "color=c=red:s=320x240", &[]);
    library::scan(&db).await.unwrap();
    let (same_id, _) = file(&db, "same.png").await;
    let (site, downloads) = site(
        &db,
        HashMap::from([
            (
                "1",
                Post {
                    bytes: std::fs::read(root.join("same.png")).unwrap(),
                    width: 160,
                    height: 120,
                    ext: "png",
                },
            ),
            (
                "2",
                Post {
                    bytes: std::fs::read(dir.path().join("other.png")).unwrap(),
                    width: 320,
                    height: 240,
                    ext: "png",
                },
            ),
            // A site that says its file is larger than the file it sends.
            (
                "4",
                Post {
                    bytes: std::fs::read(root.join("same.png")).unwrap(),
                    width: 320,
                    height: 240,
                    ext: "png",
                },
            ),
        ]),
    )
    .await;
    found_on_fixture(&db, &site, &same_id, "1").await;
    found_on_fixture(&db, &site, &same_id, "2").await;
    // A post deleted from its site since its tags were copied.
    found_on_fixture(&db, &site, &same_id, "3").await;
    found_on_fixture(&db, &site, &same_id, "4").await;

    assert_eq!(check(&db, &transport()).await.unwrap(), 0);
    assert_eq!(
        downloads.load(Ordering::Relaxed),
        2,
        "only the posts said to be larger are downloaded"
    );
    assert!(replaced(&db).await.is_empty());
    let outcomes: Vec<String> = db
        .call(|c| {
            let mut s = c.prepare("SELECT outcome FROM quality_checks ORDER BY remote_id")?;
            let rows = s
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(
        outcomes,
        ["not-better", "other-picture", "unavailable", "not-better"]
    );
    // Each post is compared once.
    check(&db, &transport()).await.unwrap();
    assert_eq!(downloads.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn it_is_off_until_turned_on() {
    if !allows_local_sites("best_quality::tests::it_is_off_until_turned_on") {
        return;
    }
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("small.png"), "testsrc=s=80x60", &[]);
    library::scan(&db).await.unwrap();
    let (id, _) = file(&db, "small.png").await;
    let (dir, _) = open();
    picture(
        &dir.path().join("large.png"),
        "testsrc=s=80x60,scale=160:120",
        &[],
    );
    let (site, downloads) = site(
        &db,
        HashMap::from([(
            "3",
            Post {
                bytes: std::fs::read(dir.path().join("large.png")).unwrap(),
                width: 160,
                height: 120,
                ext: "png",
            },
        )]),
    )
    .await;
    found_on_fixture(&db, &site, &id, "3").await;
    assert_eq!(check(&db, &transport()).await.unwrap(), 0);
    assert_eq!(downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn data_that_reaches_a_replaced_file_late_moves_to_the_new_one() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("old.png"), "testsrc=s=80x60", &[]);
    picture(&root.join("new.png"), "testsrc=s=160x120", &[]);
    library::scan(&db).await.unwrap();
    let (old_id, old_sha) = file(&db, "old.png").await;
    let (new_id, new_sha) = file(&db, "new.png").await;
    let (old, new, ids) = (
        old_sha.clone(),
        new_sha.clone(),
        (old_id.clone(), new_id.clone()),
    );
    db.call(move |c| {
        let (old_id, new_id) = ids;
        record(c, &old, &new)?;
        c.execute(&format!("INSERT INTO trash (sha256, trashed_at) VALUES (?1, {NOW})"), [&old])?;
        // A star given on another device before it heard of the replacement, older than the
        // one the new file has, and a mark later than the new file's.
        c.execute(
            "INSERT INTO file_votes (file_id, score, last_vote_at) VALUES (?1, 1, '2026-01-01T00:00:00.000Z'), (?2, 4, '2026-02-01T00:00:00.000Z')",
            params![old_id, new_id],
        )?;
        c.execute(
            "INSERT INTO read_marks (scope, item_key, user_id, read_at) VALUES ('file', ?1, ?3, '2026-03-01T00:00:00.000Z'), ('file', ?2, ?3, '2026-01-01T00:00:00.000Z')",
            params![old_id, new_id, OWNER_ID],
        )?;
        c.execute(
            &format!("INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at) VALUES (?1, 'late', 'late', 'general', 'MANUAL', {NOW}, {NOW})"),
            [&old_id],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    assert_eq!(db.call(realign).await.unwrap(), 1);
    assert_eq!(
        db.call(realign).await.unwrap(),
        0,
        "nothing is left to move"
    );

    let (tags, star) = kept(&db, &new_sha).await;
    assert_eq!((tags, star), (vec!["late".to_owned()], Some(4)));
    let (lookup, user) = (new_id.clone(), OWNER_ID);
    let read: String = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT read_at FROM read_marks WHERE scope = 'file' AND item_key = ?1 AND user_id = ?2",
                params![lookup, user],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(read, "2026-03-01T00:00:00.000Z");
    assert_eq!(kept(&db, &old_sha).await, (Vec::new(), None));

    // A replaced file restored from the trash keeps what it gets.
    let old = old_sha.clone();
    db.call(move |c| {
        c.execute("DELETE FROM trash WHERE sha256 = ?1", [&old])?;
        c.execute(
            &format!("INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at) VALUES (?1, 'restored', 'restored', 'general', 'MANUAL', {NOW}, {NOW})"),
            [&old_id],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(db.call(realign).await.unwrap(), 0);
    assert_eq!(kept(&db, &old_sha).await.0, vec!["restored".to_owned()]);
}

#[tokio::test]
async fn the_progress_counts_compared_pictures_outcomes_and_the_latest_replacement() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("old.png"), "testsrc=s=80x60", &[]);
    picture(&root.join("new.png"), "testsrc=s=160x120", &[]);
    picture(&root.join("other.png"), "testsrc2=s=80x60", &[]);
    picture(&root.join("online.png"), "testsrc2=s=40x30", &[]);
    library::scan(&db).await.unwrap();
    let (_, old) = file(&db, "old.png").await;
    let (new_id, new) = file(&db, "new.png").await;
    let (other_id, other) = file(&db, "other.png").await;
    let (_, online) = file(&db, "online.png").await;
    let ids = (new_id.clone(), other_id);
    db.call(move |c| {
        record(c, &old, &new)?;
        // Another device replaced a picture this one never had.
        record(c, "elsewhere-old", "elsewhere-new")?;
        // The favorites sync queued a better post for a picture whose original is not here.
        c.execute("UPDATE files SET location_type = 'REMOTE' WHERE sha256 = ?1", [&online])?;
        c.execute(
            &format!("INSERT INTO quality_checks (sha256, provider, remote_id, checked_at, outcome) VALUES (?1, 'e621', '4', {NOW}, 'queued')"),
            [&online],
        )?;
        c.execute(&format!("INSERT INTO trash (sha256, trashed_at) VALUES (?1, {NOW})"), [&old])?;
        for id in [&ids.0, &ids.1] {
            c.execute(
                &format!("INSERT INTO file_tags (file_id, tag, category, source, source_url, created_at, updated_at)
                  VALUES (?1, 'found', 'general', 'fixture', 'https://e621.net/posts/1', {NOW}, {NOW})"),
                [id],
            )?;
        }
        c.execute(
            &format!("INSERT INTO quality_checks (sha256, provider, remote_id, checked_at, outcome) VALUES
              (?1, 'e621', '1', {NOW}, 'replaced'), (?2, 'e621', '2', {NOW}, 'not-better'), (?2, 'e621', '3', {NOW}, 'unavailable')"),
            [&old, &other],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    let progress = db.call(summary).await.unwrap();

    assert_eq!(progress["enabled"], false);
    assert_eq!(
        progress["pictures"], 3,
        "the two left and the one replaced here"
    );
    assert_eq!(progress["compared"], 2);
    assert_eq!(
        progress["outcomes"],
        json!({"replaced": 2, "not-better": 1, "other-picture": 0, "unavailable": 1, "queued": 0, "failed": 0, "no-size": 0})
    );
    let recent = progress["recent"].as_array().unwrap();
    assert_eq!(recent.len(), 2);
    let recent = recent.iter().find(|r| r["provider"] == "e621").unwrap();
    let recent = std::slice::from_ref(recent);
    assert_eq!(recent[0]["provider"], "e621");
    assert_eq!(recent[0]["fileId"], new_id.as_str());
    assert_eq!(
        (
            &recent[0]["before"]["width"],
            &recent[0]["before"]["height"],
            &recent[0]["before"]["extension"]
        ),
        (&json!(80), &json!(60), &json!("png"))
    );
    assert_eq!(
        (&recent[0]["after"]["width"], &recent[0]["after"]["height"]),
        (&json!(160), &json!(120))
    );
}

#[tokio::test]
async fn catching_up_replaces_what_it_can_and_stops_when_only_failing_posts_are_left() {
    if !allows_local_sites(
        "best_quality::tests::catching_up_replaces_what_it_can_and_stops_when_only_failing_posts_are_left",
    ) {
        return;
    }
    let (dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(
        &root.join("upload.jpg"),
        "testsrc=s=160x120",
        &["-q:v", "20"],
    );
    picture(
        &root.join("broken.jpg"),
        "testsrc2=s=160x120",
        &["-q:v", "20"],
    );
    picture(&dir.path().join("original.png"), "testsrc=s=160x120", &[]);
    library::scan(&db).await.unwrap();
    let (upload_id, upload_sha) = file(&db, "upload.jpg").await;
    let (broken_id, broken_sha) = file(&db, "broken.jpg").await;
    let (site, downloads) = site(
        &db,
        HashMap::from([
            (
                "7",
                Post {
                    bytes: std::fs::read(dir.path().join("original.png")).unwrap(),
                    width: 160,
                    height: 120,
                    ext: "png",
                },
            ),
            // Announced as better, but its file is not a picture: the download fails every time.
            (
                "8",
                Post {
                    bytes: b"not a picture".to_vec(),
                    width: 320,
                    height: 240,
                    ext: "png",
                },
            ),
        ]),
    )
    .await;
    found_on_fixture(&db, &site, &upload_id, "7").await;
    found_on_fixture(&db, &site, &broken_id, "8").await;

    let replaced_count = tokio::time::timeout(Duration::from_secs(30), catch_up(&db, &transport()))
        .await
        .expect("a post that always fails does not keep the window busy")
        .unwrap();

    assert_eq!(replaced_count, 1);
    assert!(trashed(&db, &upload_sha).await);
    assert!(!trashed(&db, &broken_sha).await, "the failing file stays");
    let broken: Vec<_> = replaced(&db)
        .await
        .into_iter()
        .filter(|(old, _)| *old == broken_sha)
        .collect();
    assert!(broken.is_empty());
    assert_eq!(downloads.load(Ordering::Relaxed), 2);
    assert_eq!(
        outcomes(&db).await,
        [
            // The new file is post 7's own file, so it is not compared with it.
            ("7".to_owned(), "not-better".to_owned()),
            ("7".to_owned(), "replaced".to_owned()),
            ("8".to_owned(), "failed".to_owned())
        ]
    );

    catch_up(&db, &transport()).await.unwrap();
    assert_eq!(
        downloads.load(Ordering::Relaxed),
        2,
        "a failed post waits a day"
    );
    db.call(|c| {
        c.execute(
            "UPDATE quality_checks SET checked_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-25 hours') WHERE remote_id = '8'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    catch_up(&db, &transport()).await.unwrap();
    assert_eq!(
        downloads.load(Ordering::Relaxed),
        3,
        "a day later it is tried again"
    );
}

/// A normalized post of the fixture site as a favorites page lists it.
fn listed(width: i64, height: i64, ext: &str, bytes: usize) -> Value {
    json!({"width": width, "height": height, "fileExt": ext, "fileSize": bytes})
}

#[tokio::test]
async fn the_favorites_sync_decides_which_favorites_are_downloaded_and_sees_a_replaced_file() {
    if !allows_local_sites("best_quality::tests::the_favorites_sync_decides_which_favorites_are_downloaded_and_sees_a_replaced_file") {
        return;
    }
    let (dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(
        &root.join("saved.png"),
        "testsrc=s=320x240,scale=160:120",
        &[],
    );
    picture(&dir.path().join("large.png"), "testsrc=s=320x240", &[]);
    library::scan(&db).await.unwrap();
    let (saved_id, saved_sha) = file(&db, "saved.png").await;
    let saved_bytes = std::fs::metadata(root.join("saved.png")).unwrap().len() as usize;
    let (_, downloads) = site(
        &db,
        HashMap::from([(
            "1",
            Post {
                bytes: std::fs::read(dir.path().join("large.png")).unwrap(),
                width: 320,
                height: 240,
                ext: "png",
            },
        )]),
    )
    .await;
    db.call(|c| {
        c.execute(
            "UPDATE user_booru_sites SET username = 'me', api_key = 'key', site_auto_sync_midnight = 1 WHERE id = 'fixture'",
            [],
        )?;
        c.execute(
            &format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT ?1, 'fixture', '1', path, {NOW}, {NOW} FROM files WHERE path LIKE '%/saved.png'"),
            [OWNER_ID],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let assess_listed = |post: Value| {
        let id = saved_id.clone();
        let db = db.clone();
        async move {
            db.call(move |c| assess(c, &id, "fixture", "1", &post))
                .await
                .unwrap()
        }
    };

    assert_eq!(check(&db, &transport()).await.unwrap(), 0);
    assert_eq!(
        downloads.load(Ordering::Relaxed),
        0,
        "a favorite waits for its sync"
    );

    // The file is the one the post had when it was saved.
    assess_listed(listed(160, 120, "png", saved_bytes)).await;
    assert_eq!(
        outcomes(&db).await,
        [("1".to_owned(), "not-better".to_owned())]
    );
    assert_eq!(check(&db, &transport()).await.unwrap(), 0);
    assert_eq!(downloads.load(Ordering::Relaxed), 0);

    // The site replaced the post's file with a larger one.
    assess_listed(listed(320, 240, "png", 1)).await;
    assert_eq!(outcomes(&db).await, [("1".to_owned(), "queued".to_owned())]);
    assert_eq!(check(&db, &transport()).await.unwrap(), 1);
    assert_eq!(downloads.load(Ordering::Relaxed), 1);
    assert!(trashed(&db, &saved_sha).await);
}

#[tokio::test]
async fn a_favorite_saved_from_its_post_is_replaced_when_the_site_replaces_the_file() {
    if !allows_local_sites("best_quality::tests::a_favorite_saved_from_its_post_is_replaced_when_the_site_replaces_the_file") {
        return;
    }
    let (dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(&dir.path().join("large.png"), "testsrc=s=320x240", &[]);
    let (site, downloads) = site(
        &db,
        HashMap::from([(
            "1",
            Post {
                bytes: std::fs::read(dir.path().join("large.png")).unwrap(),
                width: 320,
                height: 240,
                ext: "png",
            },
        )]),
    )
    .await;
    // The name GoonCave gives a favorite of the post, which is also where the better copy would go.
    let name = format!("favorite-{}-1.png", favorite_library::site_hash(&site));
    picture(&root.join(&name), "testsrc=s=320x240,scale=160:120", &[]);
    library::scan(&db).await.unwrap();
    let (saved_id, saved_sha) = file(&db, &name).await;
    db.call(move |c| {
        c.execute(
            &format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT ?1, 'fixture', '1', path, {NOW}, {NOW} FROM files WHERE id = ?2"),
            params![OWNER_ID, saved_id],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    assert_eq!(check(&db, &transport()).await.unwrap(), 1);
    assert_eq!(downloads.load(Ordering::Relaxed), 1);
    assert!(trashed(&db, &saved_sha).await);
    assert!(
        root.join(&name).exists(),
        "the old file stays until the trash empties"
    );
}

#[tokio::test]
async fn the_sync_looks_again_only_at_a_post_whose_file_changed() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("saved.png"), "testsrc=s=160x120", &[]);
    library::scan(&db).await.unwrap();
    let (id, _) = file(&db, "saved.png").await;
    let read = |db: &Database| {
        let db = db.clone();
        async move {
            db.call(|c| {
                Ok(
                    c.query_row("SELECT outcome, checked_at FROM quality_checks", [], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?,
                )
            })
            .await
            .unwrap()
        }
    };
    let run = |post: Value| {
        let (db, id) = (db.clone(), id.clone());
        async move {
            db.call(move |c| assess(c, &id, "fixture", "1", &post))
                .await
                .unwrap()
        }
    };

    // A file the library no longer has is left alone.
    db.call(|c| assess(c, "gone", "fixture", "1", &listed(320, 240, "png", 9)))
        .await
        .unwrap();
    assert!(outcomes(&db).await.is_empty());

    // The worker never compares a GIF, so none is queued.
    run(json!({"fileExt": "gif"})).await;
    assert!(outcomes(&db).await.is_empty());

    // A post that does not say what its file is would cost the worker a request for nothing.
    run(json!({"fileExt": "png"})).await;
    assert_eq!(read(&db).await.0, "no-size");

    // The worker's verdict stays while the post says the same.
    run(listed(160, 120, "png", 9)).await;
    let first = read(&db).await;
    assert_eq!(first.0, "not-better");
    db.call(|c| {
        c.execute("UPDATE quality_checks SET outcome = 'other-picture'", [])?;
        Ok(())
    })
    .await
    .unwrap();
    run(listed(160, 120, "png", 9)).await;
    assert_eq!(read(&db).await.0, "other-picture");
    run(listed(320, 240, "png", 9)).await;
    assert_eq!(read(&db).await.0, "queued");
}

#[tokio::test]
async fn a_post_on_a_site_turned_off_takes_no_place_in_a_round() {
    if !allows_local_sites(
        "best_quality::tests::a_post_on_a_site_turned_off_takes_no_place_in_a_round",
    ) {
        return;
    }
    let (_dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(&root.join("small.png"), "testsrc=s=80x60", &[]);
    library::scan(&db).await.unwrap();
    site(&db, HashMap::new()).await;
    db.call(|c| {
        c.execute(
            &format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT ?1, 'fixture', '5', path, {NOW}, {NOW} FROM files WHERE path LIKE '%/small.png'"),
            [OWNER_ID],
        )?;
        c.execute("UPDATE user_booru_sites SET enabled = 0 WHERE id = 'fixture'", [])?;
        Ok(())
    })
    .await
    .unwrap();
    let sites = boorus::sites(&db).await.unwrap();

    let found = db.call(move |c| waiting(c, &sites)).await.unwrap();

    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test]
async fn a_site_that_does_not_answer_is_left_for_a_later_round_and_nothing_is_recorded() {
    if !allows_local_sites("best_quality::tests::a_site_that_does_not_answer_is_left_for_a_later_round_and_nothing_is_recorded") {
        return;
    }
    let (_dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(&root.join("one.png"), "testsrc=s=80x60", &[]);
    picture(&root.join("two.png"), "testsrc2=s=80x60", &[]);
    library::scan(&db).await.unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(move || {
        counted.fetch_add(1, Ordering::Relaxed);
        async { axum::http::StatusCode::SERVICE_UNAVAILABLE }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let saved = base.clone();
    db.call(move |c| {
        c.execute(
            &format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
             VALUES ('down', ?1, 'Down', 'e621', ?2, 0, 1, 0, {NOW}, {NOW})"),
            params![OWNER_ID, saved],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let site = boorus::sites(&db)
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == "down")
        .unwrap();
    for (name, post) in [("one.png", "1"), ("two.png", "2")] {
        let (id, _) = file(&db, name).await;
        found_on_fixture(&db, &site, &id, post).await;
    }

    assert_eq!(catch_up(&db, &transport()).await.unwrap(), 0);

    assert_eq!(
        asked.load(Ordering::Relaxed),
        1,
        "one request tells the site is down"
    );
    assert!(outcomes(&db).await.is_empty());
}

#[tokio::test]
async fn a_post_that_gives_no_size_is_asked_once() {
    if !allows_local_sites("best_quality::tests::a_post_that_gives_no_size_is_asked_once") {
        return;
    }
    let (_dir, db) = open_on().await;
    let root = db.library().root.clone();
    picture(&root.join("small.png"), "testsrc=s=80x60", &[]);
    library::scan(&db).await.unwrap();
    let (id, _) = file(&db, "small.png").await;
    let (site, downloads) = site(
        &db,
        HashMap::from([(
            "6",
            Post {
                bytes: std::fs::read(root.join("small.png")).unwrap(),
                width: 0,
                height: 0,
                ext: "png",
            },
        )]),
    )
    .await;
    found_on_fixture(&db, &site, &id, "6").await;

    check(&db, &transport()).await.unwrap();
    assert_eq!(
        outcomes(&db).await,
        [("6".to_owned(), "no-size".to_owned())]
    );

    // Long after the recheck of posts found by tagging, it is still not asked again.
    db.call(|c| {
        c.execute(
            "UPDATE quality_checks SET checked_at = '2020-01-01T00:00:00.000Z'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    check(&db, &transport()).await.unwrap();
    let checked: String = db
        .call(|c| Ok(c.query_row("SELECT checked_at FROM quality_checks", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(checked, "2020-01-01T00:00:00.000Z");
    assert_eq!(downloads.load(Ordering::Relaxed), 0);
}
