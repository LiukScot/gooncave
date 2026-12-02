use super::*;
use crate::db::write_setting;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    (dir, db)
}

#[tokio::test]
async fn a_cache_folder_the_system_emptied_reads_as_nothing_kept() {
    let dir = tempfile::tempdir().unwrap();
    let caches = dir.path().join("Caches");
    let db = Database::open_with_cache(
        &dir.path().join("data"),
        &dir.path().join("library"),
        &caches,
    )
    .unwrap();
    put(&db, "post:1", "post", "application/json", b"{}")
        .await
        .unwrap();
    let file = caches.join(id("post:1"));
    assert!(file.is_file());
    std::fs::remove_file(file).unwrap();
    assert!(get(&db, "post:1").await.unwrap().is_none());
    let used: i64 = db
        .call(|c| Ok(c.query_row("SELECT bytes FROM cache_usage", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(used, 0);
}

async fn age(db: &Database, key: &str, seconds: i64) {
    let id = id(key);
    db.call(move |c| {
            c.execute(
                "UPDATE cache_entries SET fetched_at = fetched_at - ?2, used_at = used_at - ?2 WHERE id = ?1",
                rusqlite::params![id, seconds],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

fn answer(
    value: Value,
    calls: &Arc<AtomicUsize>,
) -> impl FnOnce() -> std::future::Ready<Result<Value>> {
    let calls = calls.clone();
    move || {
        calls.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(value))
    }
}

fn offline() -> std::future::Ready<Result<Value>> {
    std::future::ready(Err(crate::booru_http::remote(crate::booru_http::OFFLINE)))
}

#[tokio::test]
async fn the_saved_copy_answers_when_the_site_cannot_be_reached() {
    let (_dir, db) = open();
    let calls = Arc::new(AtomicUsize::new(0));
    remember(
        &db,
        "search:a",
        Keep::Fallback,
        answer(json!("kept"), &calls),
    )
    .await
    .unwrap();
    age(&db, "search:a", 1).await;
    let shown = remember(&db, "search:a", Keep::Fallback, offline)
        .await
        .unwrap();
    assert_eq!(shown, json!("kept"));
    assert!(remember(&db, "search:b", Keep::Fallback, offline)
        .await
        .is_err());
}

#[tokio::test]
async fn a_stale_copy_answers_at_once_and_is_refreshed_for_next_time() {
    // REFRESHING is shared by the whole process: a test that refreshes in the background needs
    // a key no other test uses, or a parallel test holding the same key stops its refresh.
    let (_dir, db) = open();
    let calls = Arc::new(AtomicUsize::new(0));
    remember(
        &db,
        "text:stale",
        Keep::Revalidate(DAY),
        answer(json!("old"), &calls),
    )
    .await
    .unwrap();
    age(&db, "text:stale", DAY + 1).await;
    let shown = remember(
        &db,
        "text:stale",
        Keep::Revalidate(DAY),
        answer(json!("new"), &calls),
    )
    .await
    .unwrap();
    assert_eq!(shown, json!("old"));
    for _ in 0..100 {
        if get(&db, "text:stale")
            .await
            .unwrap()
            .is_some_and(|e| e.bytes == b"\"new\"")
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the background refresh did not save the new answer");
}

#[tokio::test]
async fn a_post_the_site_removed_stops_answering_from_the_cache() {
    let (_dir, db) = open();
    let calls = Arc::new(AtomicUsize::new(0));
    remember(
        &db,
        "text:removed",
        Keep::Revalidate(DAY),
        answer(json!("old"), &calls),
    )
    .await
    .unwrap();
    age(&db, "text:removed", DAY + 1).await;
    let removed =
        || std::future::ready(Err(crate::booru_http::remote(crate::booru_http::NOT_FOUND)));
    let shown = remember(&db, "text:removed", Keep::Revalidate(DAY), removed)
        .await
        .unwrap();
    assert_eq!(shown, json!("old"));
    for _ in 0..100 {
        if get(&db, "text:removed").await.unwrap().is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the copy of a removed post was kept");
}

#[tokio::test]
async fn the_sweep_removes_only_cache_files_no_entry_lists() {
    let (_dir, db) = open();
    put(&db, "post:1", "post", "application/json", b"{}")
        .await
        .unwrap();
    let folder = db.library().cache.clone();
    let unlisted = folder.join(id("post:2"));
    std::fs::write(&unlisted, b"{}").unwrap();
    let stray = folder.join("notes.txt");
    std::fs::write(&stray, b"not the cache's").unwrap();
    sweep(&db).await.unwrap();
    assert!(!unlisted.exists());
    assert!(stray.exists());
    assert!(get(&db, "post:1").await.unwrap().is_some());
}

#[tokio::test]
async fn over_the_limit_the_entries_used_least_recently_go_first() {
    let (_dir, db) = open();
    db.call(|c| write_setting(c, "extra.cacheLimitGb", &json!(1)))
        .await
        .unwrap();
    // Rows claim their size, so the test needs no gigabytes on disk.
    put(&db, "media:old", "media", "image/jpeg", b"o")
        .await
        .unwrap();
    put(&db, "media:used", "media", "image/jpeg", b"u")
        .await
        .unwrap();
    age(&db, "media:old", 3 * DAY).await;
    age(&db, "media:used", 3 * DAY).await;
    assert!(get(&db, "media:used").await.unwrap().is_some());
    let half = (GB / 2) as i64;
    db.call(move |c| {
        c.execute("UPDATE cache_entries SET bytes = ?1", [half])?;
        Ok(())
    })
    .await
    .unwrap();
    put(&db, "media:new", "media", "image/jpeg", b"n")
        .await
        .unwrap();
    assert!(get(&db, "media:old").await.unwrap().is_none());
    assert!(!path(&db, &id("media:old")).exists());
    assert!(get(&db, "media:used").await.unwrap().is_some());
    assert!(get(&db, "media:new").await.unwrap().is_some());
    assert!(db.call(|c| used(c)).await.unwrap() <= GB);
}

#[tokio::test]
async fn an_unlimited_cache_keeps_everything() {
    let (_dir, db) = open();
    db.call(|c| write_setting(c, "extra.cacheLimitGb", &json!(0)))
        .await
        .unwrap();
    put(&db, "media:a", "media", "image/jpeg", b"a")
        .await
        .unwrap();
    db.call(|c| {
        c.execute("UPDATE cache_entries SET bytes = ?1", [(20 * GB) as i64])?;
        Ok(())
    })
    .await
    .unwrap();
    put(&db, "media:b", "media", "image/jpeg", b"b")
        .await
        .unwrap();
    assert!(get(&db, "media:a").await.unwrap().is_some());
}

#[tokio::test]
async fn a_row_whose_file_is_gone_is_forgotten() {
    let (_dir, db) = open();
    put(&db, "media:a", "media", "image/png", b"a")
        .await
        .unwrap();
    std::fs::remove_file(path(&db, &id("media:a"))).unwrap();
    assert!(get(&db, "media:a").await.unwrap().is_none());
    assert_eq!(db.call(|c| used(c)).await.unwrap(), 0);
}
