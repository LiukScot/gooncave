use super::*;

#[test]
fn a_copy_keeps_every_file_and_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("from"), dir.path().join("to"));
    std::fs::create_dir_all(from.join("a/b")).unwrap();
    std::fs::write(from.join("top.png"), b"top").unwrap();
    std::fs::write(from.join("a/b/deep.png"), b"deep").unwrap();
    std::fs::create_dir_all(&to).unwrap();
    copy_tree(&from, &to).unwrap();
    assert_eq!(std::fs::read(to.join("top.png")).unwrap(), b"top");
    assert_eq!(std::fs::read(to.join("a/b/deep.png")).unwrap(), b"deep");
}

#[tokio::test]
async fn the_library_follows_the_app_to_a_new_container() {
    let dir = tempfile::tempdir().unwrap();
    let container = |name: &str| dir.path().join(name).join("Library/app");
    let (old, new) = (container("A"), container("B"));
    let picture = old.join("library/one.png");
    std::fs::create_dir_all(picture.parent().unwrap()).unwrap();
    crate::sync::tests::picture(&picture, "testsrc=s=64x48");
    {
        let db = Database::open(&old, &old.join("library")).unwrap();
        crate::library::scan(&db).await.unwrap();
        db.call(|c| {
                c.execute_batch(&format!(
                    "INSERT INTO file_tags (file_id, tag, source, category, created_at, updated_at)
                       SELECT id, 'kept', 'manual', 'general', {NOW}, {NOW} FROM files;
                     INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
                       SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files;
                     -- What builds that did not follow their container left: a newer row for
                     -- the same file, and a row waiting for sync that a favorite points at.
                     INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status)
                       SELECT 'older', user_id, replace(path, '/A/', '/Z/'), type, created_at, created_at, status FROM folders;
                     INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, created_at, updated_at)
                       SELECT 'later-copy', 'older', 'LOCAL', replace(path, '/A/', '/Z/'), size_bytes, mtime, sha256, media_type, '2999-01-01', '2999-01-01' FROM files;
                     INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, created_at, updated_at)
                       SELECT 'waiting', 'older', 'REMOTE', replace(path, '/A/', '/Z/') || '.remote', size_bytes, mtime, sha256, media_type, created_at, created_at FROM files WHERE id <> 'later-copy';
                     INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
                       SELECT '{OWNER_ID}', 'e621', '2', path, {NOW}, {NOW} FROM files WHERE id = 'waiting';
                     INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
                       SELECT 'tag', json_array(sha256, 'only-on-the-later-copy', 'MANUAL'), '{{}}', {NOW}, 1 FROM files WHERE id = 'later-copy';",
                    NOW = crate::library::NOW
                ))?;
                Ok(())
            })
            .await
            .unwrap();
    }
    // The update: iOS moves everything to the new container.
    std::fs::rename(dir.path().join("A"), dir.path().join("B")).unwrap();

    let db = Database::open(&new, &new.join("library")).unwrap();
    crate::library::scan(&db).await.unwrap();
    let rows: Vec<(String, String, i64)> = db
            .call(|c| {
                let mut s = c.prepare(
                    "SELECT f.path, fav.file_path, (SELECT count(*) FROM file_tags t WHERE t.file_id = f.id) FROM files f, favorite_items fav ORDER BY fav.remote_id",
                )?;
                let rows = s
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })
            .await
            .unwrap();
    let moved = new.join("library/one.png").canonicalize().unwrap();
    let moved = moved.to_string_lossy().into_owned();
    assert_eq!(
        rows,
        vec![(moved.clone(), moved.clone(), 1), (moved.clone(), moved, 1)],
        "one row, with its tag and both favorites"
    );
    let reapplied: i64 = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT applied FROM sync_records WHERE kind = 'tag'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(
        reapplied, 0,
        "what only the dropped row had comes back from sync"
    );
}

#[tokio::test]
async fn a_library_moves_with_its_records() {
    let dir = tempfile::tempdir().unwrap();
    let (data, old, new) = (
        dir.path().join("data"),
        dir.path().join("Pictures/gooncave"),
        dir.path().join("data/library"),
    );
    std::fs::create_dir_all(old.join("art")).unwrap();
    let picture = old.join("art/one.png");
    crate::sync::tests::picture(&picture, "testsrc=s=64x48");
    {
        let db = Database::open(&data, &old).unwrap();
        crate::library::scan(&db).await.unwrap();
        db.call(|c| {
            c.execute(
                &format!(
                    "INSERT INTO file_tags (file_id, tag, source, category, created_at, updated_at)
                     SELECT id, 'kept', 'manual', 'general', {NOW}, {NOW} FROM files",
                    NOW = crate::library::NOW
                ),
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    let db = Database::open_moving(&data, &new, &old).unwrap();
    assert!(new.join("art/one.png").is_file());
    assert!(!old.exists(), "the old folder is gone");
    crate::library::scan(&db).await.unwrap();
    let (path, tags): (String, i64) = db
            .call(|c| {
                Ok(c.query_row(
                    "SELECT f.path, (SELECT count(*) FROM file_tags t WHERE t.file_id = f.id) FROM files f",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .await
            .unwrap();
    assert!(
        Path::new(&path).starts_with(new.canonicalize().unwrap()),
        "{path}"
    );
    assert_eq!(tags, 1, "the file keeps its tags");

    drop(db);
    let again = Database::open_moving(&data, &new, &old).unwrap();
    assert_eq!(
        again.library().root,
        new.canonicalize().unwrap(),
        "a second start moves nothing"
    );
}

/// In a folder that cannot be written a rename fails, as it does across file systems, and the
/// library is copied instead.
fn writable(folder: &Path, yes: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if yes { 0o755 } else { 0o555 };
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn a_library_whose_records_cannot_move_stays_whole_where_it_was() {
    for renamed in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (data, old, new) = (
            dir.path().join("data"),
            dir.path().join("Pictures/gooncave"),
            dir.path().join("data/library"),
        );
        std::fs::create_dir_all(&old).unwrap();
        crate::sync::tests::picture(&old.join("one.png"), "testsrc=s=64x48");
        {
            let db = Database::open(&data, &old).unwrap();
            crate::library::scan(&db).await.unwrap();
            db.call(|c| {
                c.execute_batch(
                    "CREATE TRIGGER refuse BEFORE UPDATE OF path ON files BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        }

        writable(old.parent().unwrap(), renamed);
        let db = Database::open_moving(&data, &new, &old).unwrap();
        writable(old.parent().unwrap(), true);
        assert_eq!(db.library().root, old.canonicalize().unwrap());
        assert!(old.join("one.png").is_file(), "the files are back");
        assert!(
            std::fs::read_dir(&new).unwrap().next().is_none(),
            "the target is empty, so the next start tries again"
        );
    }
}

#[test]
fn a_library_that_cannot_be_renamed_is_copied_even_if_the_old_folder_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (data, old, new) = (
        dir.path().join("data"),
        dir.path().join("Pictures/gooncave"),
        dir.path().join("data/library"),
    );
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("one.png"), b"one").unwrap();
    drop(Database::open(&data, &old).unwrap());

    writable(old.parent().unwrap(), false);
    let db = Database::open_moving(&data, &new, &old).unwrap();
    writable(old.parent().unwrap(), true);
    assert_eq!(db.library().root, new.canonicalize().unwrap());
    assert_eq!(std::fs::read(new.join("one.png")).unwrap(), b"one");
}
