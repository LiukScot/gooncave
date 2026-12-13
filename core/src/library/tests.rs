use super::*;

#[tokio::test]
async fn a_file_freed_while_the_scan_listed_its_folder_keeps_its_row() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let rows = database
            .call(|c| {
                c.execute_batch(&format!("
                    INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                      VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                    INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                      VALUES ('freed', 'd', '/library/favorite.png', 1, {NOW}, 'a', 'IMAGE', 'LOCAL', {NOW}, {NOW}),
                        ('deleted', 'd', '/library/gone.png', 1, {NOW}, 'b', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                "))?;
                // What the clean-up does after the scan read the rows: the original left the
                // device, and the row now names the synced copy.
                c.execute("UPDATE files SET location_type = 'REMOTE', path = '/library/Synced/a' WHERE id = 'freed'", [])?;
                forget_vanished(c, vec![
                    ("freed".into(), "/library/favorite.png".into()),
                    ("deleted".into(), "/library/gone.png".into()),
                ])?;
                let mut s = c.prepare("SELECT id FROM files ORDER BY id")?;
                let ids = s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(ids)
            })
            .await
            .unwrap();
    assert_eq!(rows, vec!["freed".to_owned()]);
}

#[test]
fn a_video_thumbnail_from_before_the_middle_rule_is_made_again() {
    let known = |thumb: &str, duration_ms| Known {
        id: "id".into(),
        size: 1,
        mtime: "m".into(),
        sha256: "s".into(),
        thumb: Some(thumb.into()),
        width: Some(320),
        height: Some(240),
        duration_ms,
    };
    let clip = Path::new("/l/clip.mp4");
    assert!(needs_thumbnail(&known("/t/abc.jpg", Some(4000)), clip));
    assert!(needs_thumbnail(
        &known("/t/abc-middle.jpg", Some(4000)),
        clip
    ));
    assert!(!needs_thumbnail(
        &known("/t/abc-picked.jpg", Some(4000)),
        clip
    ));
    // Too short to seek: its first frame is still the right one.
    assert!(!needs_thumbnail(&known("/t/abc.jpg", Some(800)), clip));
    assert!(!needs_thumbnail(&known("/t/abc.jpg", None), clip));
    assert!(!needs_thumbnail(
        &known("/t/abc.jpg", Some(4000)),
        Path::new("/l/photo.png")
    ));
}

#[test]
fn timestamps_match_the_reference_format() {
    let time = SystemTime::UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_999);
    assert_eq!(iso_millis(time), "2023-11-14T22:13:20.123Z");
}

#[tokio::test]
async fn a_scan_leaves_out_favorites_still_downloading_and_gives_a_gif_no_length() {
    let dir = tempfile::tempdir().unwrap();
    let database = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let root = database.library().root.clone();
    let gif = root.join("moving.gif");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=32x32:r=10:d=1",
            "-y",
        ])
        .arg(&gif)
        .status()
        .unwrap();
    assert!(status.success());
    let part = |name: &str| root.join(format!("{}{name}", crate::favorite_library::PART_PREFIX));
    std::fs::copy(&gif, part("a1b2c3.gif")).unwrap();
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
    let left_behind = part("d4e5f6.mp4");
    std::fs::File::create(&left_behind)
        .unwrap()
        .set_modified(hour_ago)
        .unwrap();
    let transfer = part(&format!("{}.mp4", "ab".repeat(32)));
    std::fs::File::create(&transfer)
        .unwrap()
        .set_modified(hour_ago)
        .unwrap();
    scan(&database).await.unwrap();
    let rows: Vec<(String, Option<i64>)> = database
        .call(|c| {
            let mut s = c.prepare("SELECT path, duration_ms FROM files")?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].0.ends_with("moving.gif"));
    assert_eq!(rows[0].1, None, "the Library shows no length on a GIF");
    assert!(part("a1b2c3.gif").exists(), "a download going on stays");
    assert!(!left_behind.exists(), "a download left behind goes");
    assert!(transfer.exists(), "an iPhone transfer waits to be adopted");
}
