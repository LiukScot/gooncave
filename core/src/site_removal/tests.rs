use super::*;
use crate::library::NOW;

/// Site `mine` has: `online` (REMOTE), `held` (downloaded, file on disk), `shared`
/// (downloaded, also linked to site `other`); `other` also has `elsewhere`.
fn seed(c: &Connection, root: &str) -> Result<()> {
    c.execute_batch(&format!(
            "INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES ('f', '{OWNER_ID}', '{root}', 'LOCAL', {NOW}, {NOW}, 'IDLE');
             INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at) VALUES
               ('mine', '{OWNER_ID}', 'Mine', 'danbooru', 'https://x.example', 0, 1, 0, {NOW}, {NOW}),
               ('other', '{OWNER_ID}', 'Other', 'danbooru', 'https://y.example', 0, 1, 1, {NOW}, {NOW});
             INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, created_at, updated_at) VALUES
               ('online', 'f', 'REMOTE', '{root}/online', 1, {NOW}, 'sha-online', 'IMAGE', {NOW}, {NOW}),
               ('held', 'f', 'LOCAL', '{root}/held.png', 1, {NOW}, 'sha-held', 'IMAGE', {NOW}, {NOW}),
               ('shared', 'f', 'LOCAL', '{root}/shared.png', 1, {NOW}, 'sha-shared', 'IMAGE', {NOW}, {NOW}),
               ('elsewhere', 'f', 'REMOTE', '{root}/elsewhere', 1, {NOW}, 'sha-elsewhere', 'IMAGE', {NOW}, {NOW});
             INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
               ('{OWNER_ID}', 'mine', '1', '{root}/online', {NOW}, {NOW}),
               ('{OWNER_ID}', 'mine', '2', '{root}/held.png', {NOW}, {NOW}),
               ('{OWNER_ID}', 'mine', '3', '{root}/shared.png', {NOW}, {NOW}),
               ('{OWNER_ID}', 'other', '3', '{root}/shared.png', {NOW}, {NOW}),
               ('{OWNER_ID}', 'other', '4', '{root}/elsewhere', {NOW}, {NOW});
             INSERT INTO file_tags (file_id, tag, category, source, created_at, updated_at) VALUES
               ('held', 'a', 'general', 'mine', {NOW}, {NOW}), ('held', 'b', 'general', 'other', {NOW}, {NOW});
             INSERT INTO site_tag_reads (file_id, source) VALUES ('held', 'mine'), ('held', 'other');
             INSERT INTO missing_favorites (provider, remote_id, noticed_at) VALUES ('mine', '2', {NOW}), ('other', '4', {NOW});
             INSERT INTO favorite_listings (provider, completed_at) VALUES ('mine', {NOW}), ('other', {NOW});
             INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
               ('file', '[\"sha-online\"]', '{{}}', {NOW}, 1);"
        ))?;
    Ok(())
}

fn files(c: &Connection) -> String {
    c.query_row(
        "SELECT group_concat(id) FROM (SELECT id FROM files ORDER BY id)",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn open() -> (tempfile::TempDir, Database, String) {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("library");
    let db = Database::open(&dir.path().join("data"), &library).unwrap();
    let root = db.library().root.to_string_lossy().into_owned();
    std::fs::write(std::path::Path::new(&root).join("held.png"), b"x").unwrap();
    (dir, db, root)
}

#[tokio::test]
async fn counts_split_online_only_from_downloaded_and_skip_files_of_other_sites() {
    let (_dir, db, root) = open();
    let found = db
        .call(move |c| {
            seed(c, &root)?;
            counts(c, "mine")
        })
        .await
        .unwrap();
    assert_eq!(
        found,
        Some(Counts {
            online_only: 1,
            downloaded: 1
        })
    );
    assert_eq!(db.call(|c| counts(c, "nope")).await.unwrap(), None);
}

#[tokio::test]
async fn removing_a_site_keeps_downloaded_files_unless_asked() {
    let (_dir, db, root) = open();
    let seeded = root.clone();
    let after = db
        .call(move |c| {
            seed(c, &seeded)?;
            let removed = remove_site(c, "mine", false)?.unwrap();
            assert!(removed.originals.is_empty());
            Ok((
                files(c),
                c.query_row(
                    "SELECT group_concat(provider || remote_id) FROM favorite_items",
                    [],
                    |r| r.get::<_, String>(0),
                )?,
                c.query_row("SELECT group_concat(source) FROM file_tags", [], |r| {
                    r.get::<_, String>(0)
                })?,
                c.query_row("SELECT group_concat(source) FROM site_tag_reads", [], |r| {
                    r.get::<_, String>(0)
                })?,
                c.query_row(
                    "SELECT applied FROM sync_records WHERE kind = 'file'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?,
                c.query_row(
                    "SELECT count(*) FROM user_booru_sites WHERE id = 'mine'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?,
                c.query_row(
                    "SELECT (SELECT group_concat(provider) FROM missing_favorites) || (SELECT group_concat(provider) FROM favorite_listings)",
                    [],
                    |r| r.get::<_, String>(0),
                )?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(after.0, "elsewhere,held,shared");
    assert_eq!(after.1, "other3,other4");
    assert_eq!(after.2, "other");
    assert_eq!(after.3, "other");
    assert_eq!(after.4, 3);
    assert_eq!(after.5, 0);
    assert_eq!(after.6, "otherother");
    assert!(std::path::Path::new(&root).join("held.png").exists());
}

#[tokio::test]
async fn removing_a_site_deletes_downloaded_files_on_request_but_not_shared_ones() {
    let (_dir, db, root) = open();
    let seeded = root.clone();
    let (left, removed) = db
        .call(move |c| {
            seed(c, &seeded)?;
            let removed = remove_site(c, "mine", true)?.unwrap();
            Ok((files(c), removed))
        })
        .await
        .unwrap();
    assert_eq!(left, "elsewhere,shared");
    clean_up(&db, removed).await.unwrap();
    assert!(!std::path::Path::new(&root).join("held.png").exists());
}
