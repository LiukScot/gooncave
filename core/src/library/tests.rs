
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
