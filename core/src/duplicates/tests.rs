use super::*;
use crate::{db::OWNER_ID, library::NOW};

#[tokio::test]
async fn copies_at_another_resolution_are_one_group_and_another_picture_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let root = db.library().root.clone();
    let ffmpeg = |args: &[&str], name: &str| {
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .args(["-frames:v", "1"])
            .arg(root.join(name))
            .status()
            .unwrap();
        assert!(status.success());
    };
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=s=640x480"], "large.jpg");
    // The small copy is the large one scaled down, as a site's lower resolution is.
    let large = root.join("large.jpg").to_string_lossy().into_owned();
    ffmpeg(&["-i", &large, "-vf", "scale=160:120"], "small.png");
    ffmpeg(&["-f", "lavfi", "-i", "smptebars=s=640x480"], "other.png");
    crate::library::scan(&db).await.unwrap();
    let result = find(&db, &Options::default(), |_| {}, &AtomicBool::new(false))
        .await
        .unwrap();
    let groups = result["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{groups:?}");
    let mut names: Vec<&str> = groups[0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().rsplit('/').next().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["large.jpg", "small.png"]);
}

#[tokio::test]
async fn two_encodings_of_one_clip_with_sound_of_different_lengths_are_one_group() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let root = db.library().root.clone();
    // A cut right after the middle frame, as in a real clip: a frame taken a moment later
    // than the middle shows the other scene.
    let clip = |quality: &str, sound: &str, name: &str| {
        let status = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y"])
                .args(["-f", "lavfi", "-i", "testsrc2=s=320x240:r=12"])
                .args(["-f", "lavfi", "-i", "smptebars=s=320x240:r=12"])
                .args(["-f", "lavfi", "-i", &format!("sine=d={sound}")])
                .args(["-filter_complex", "[0:v]trim=end_frame=76,setpts=PTS-STARTPTS[a];[1:v]trim=end_frame=74,setpts=PTS-STARTPTS[b];[a][b]concat=n=2:v=1:a=0[v]"])
                .args(["-map", "[v]", "-map", "2:a", "-c:v", "libx264", "-crf", quality])
                .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
                .arg(root.join(name))
                .status()
                .unwrap();
        assert!(status.success());
    };
    clip("18", "12.5", "sharp.mp4");
    // The same 150 frames, encoded smaller, with a sound track 0.1 s longer.
    clip("30", "12.6", "small.mp4");
    crate::library::scan(&db).await.unwrap();
    let result = find(&db, &Options::default(), |_| {}, &AtomicBool::new(false))
        .await
        .unwrap();
    let groups = result["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{result}");
    assert_eq!(groups[0]["files"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn two_sets_of_copies_with_one_shape_are_two_groups() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let root = db.library().root.clone();
    let ffmpeg = |args: &[&str], name: &str| {
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .args(["-frames:v", "1"])
            .arg(root.join(name))
            .status()
            .unwrap();
        assert!(status.success());
    };
    for (source, name) in [("testsrc", "test"), ("smptebars", "bars")] {
        ffmpeg(
            &["-f", "lavfi", "-i", &format!("{source}=s=640x480")],
            &format!("{name}-large.jpg"),
        );
        let large = root
            .join(format!("{name}-large.jpg"))
            .to_string_lossy()
            .into_owned();
        ffmpeg(
            &["-i", &large, "-vf", "scale=160:120"],
            &format!("{name}-small.png"),
        );
    }
    crate::library::scan(&db).await.unwrap();
    let result = find(&db, &Options::default(), |_| {}, &AtomicBool::new(false))
        .await
        .unwrap();
    let groups = result["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    // The duplicate policy treats one key as one group: a failure in one set would stop
    // the clean-up of the other, and its kept file would stand for both.
    assert_ne!(groups[0]["key"], groups[1]["key"]);
}

#[test]
fn shapes_within_three_percent_join_and_others_stay_apart() {
    let groups = shape_groups(vec![
        ("IMAGE".into(), 1280, 940, 1),
        ("IMAGE".into(), 3103, 2279, 1),
        ("IMAGE".into(), 1000, 1000, 1),
        ("VIDEO".into(), 1280, 940, 1),
    ]);
    assert_eq!(
        groups,
        [("IMAGE".to_string(), vec![(3103, 2279), (1280, 940)])]
    );
}

#[tokio::test]
async fn a_finished_scan_turns_stale_when_a_copy_arrives_later() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let add = |id: &'static str| {
        db.call(move |c| {
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,width,height,created_at,updated_at) VALUES (?1,'folder','LOCAL',?2,1,{NOW},?1,'IMAGE',10,10,{NOW},{NOW})"), params![id, format!("/fixture/{id}.png")])?;
                Ok(())
            })
    };
    db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"), [OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    add("first").await.unwrap();
    let result = find(&db, &Options::default(), |_| {}, &AtomicBool::new(false))
        .await
        .unwrap();
    db.duplicates
        .update(json!({"status": "done", "result": result}));
    assert_eq!(status(State(db.clone())).await.unwrap().0["stale"], false);

    add("copy").await.unwrap();
    let state = status(State(db.clone())).await.unwrap().0;
    assert_eq!(state["stale"], true);
    assert!(
        state["result"]["groups"].is_array(),
        "the old result stays usable meanwhile"
    );
}

#[test]
fn video_signatures_survive_the_cache_round_trip() {
    let signature = Signature::Video(vec![vec![1, 2, 3], vec![9]]);
    let decoded = Signature::decode("VIDEO", &signature.encode()).unwrap();
    assert_eq!(compare(&signature, &decoded), 0.0);
    let Signature::Video(frames) = decoded else {
        panic!("decoded as an image")
    };
    assert_eq!(frames, vec![vec![1, 2, 3], vec![9]]);
    assert!(Signature::decode("VIDEO", &[2, 0, 0, 0, 5, 0, 0, 0, 1]).is_none());
}

#[test]
fn signatures_of_different_kinds_or_lengths_never_match() {
    assert_eq!(
        compare(
            &Signature::Image(vec![0; 4]),
            &Signature::Video(vec![vec![0; 4]])
        ),
        1.0
    );
    assert_eq!(difference(&[0, 0], &[0, 0, 0]), 1.0);
    assert_eq!(difference(&[0, 255], &[255, 255]), 0.5);
}

#[test]
fn default_threshold_keeps_a_small_edit_apart() {
    let threshold = Options::default().pixel_threshold;
    let original = vec![100u8; 1000];
    let mut edited = original.clone();
    // a retouch: mean difference 0.002, well above an identical picture's 0
    edited[..10].fill(150);
    assert!(difference(&original, &edited) > threshold);
    assert!(difference(&original, &original) <= threshold);
}

#[test]
fn a_local_edit_is_kept_apart_though_its_mean_difference_is_tiny() {
    let threshold = Options::default().pixel_threshold;
    let original = Signature::Image(vec![100u8; 9216]);
    let mut edited = vec![100u8; 9216];
    // one sample of a 96x96 grid: mean difference 0.00002, far below the threshold
    edited[500] = 160;
    let edited = Signature::Image(edited);
    assert!(compare(&original, &edited) <= threshold);
    assert!(!same_picture(&original, &edited, threshold));
}

#[test]
fn videos_with_different_frame_counts_never_match() {
    let frame = vec![128u8; 16];
    let one = Signature::Video(vec![frame.clone()]);
    let three = Signature::Video(vec![frame.clone(), vec![0; 16], vec![255; 16]]);
    assert_eq!(compare(&one, &three), 1.0);
    assert!(!same_picture(&one, &three, 0.5));
    assert!(same_picture(&three, &three, 0.0));
}

#[test]
fn block_difference_ignores_scattered_preview_noise_but_not_a_retouched_patch() {
    let original = vec![100u8; 9216];
    // every seventh sample is far off, as along the edges of a blurred preview
    let scattered: Vec<u8> = (0..9216)
        .map(|i| if i % 7 == 0 { 142 } else { 100 })
        .collect();
    assert!(largest_difference(&original, &scattered) > 24.0 / 255.0);
    assert!(largest_block_difference(&original, &scattered) < 24.0 / 255.0);
    let mut retouched = original.clone();
    for y in 40..46 {
        retouched[y * 96 + 40..y * 96 + 46].fill(200);
    }
    assert!(largest_block_difference(&original, &retouched) > 24.0 / 255.0);
}

#[test]
fn encoding_noise_is_still_one_picture() {
    let threshold = Options::default().pixel_threshold;
    let original = Signature::Image(vec![100u8; 9216]);
    // one sample in ten is a level off: a re-encode, not an edit
    let noisy = Signature::Image(
        (0..9216)
            .map(|i| if i % 10 == 0 { 101 } else { 100 })
            .collect(),
    );
    assert!(same_picture(&original, &noisy, threshold));
}

#[test]
fn videos_of_one_length_are_compared_however_far_apart_their_sizes() {
    let durations = [
        Some(12_544),
        Some(30_000),
        None,
        Some(12_500),
        Some(20_000),
        Some(0),
    ];
    assert_eq!(near_duration_pairs(&durations, usize::MAX), vec![(0, 3)]);
    // Closest lengths first, so a small budget keeps the likeliest copies.
    let durations = [Some(10_000), Some(10_150), Some(10_010)];
    assert_eq!(near_duration_pairs(&durations, 1), vec![(0, 2)]);
    assert_eq!(near_duration_pairs(&durations, usize::MAX).len(), 3);
}

#[test]
fn comparison_pairs_cover_small_groups_and_respect_the_budget() {
    let sizes: Vec<(i64, &str)> = (0..20).map(|i| (i, "f")).collect();
    let all = comparison_pairs(&sizes, u64::MAX);
    assert_eq!(all.len(), 20 * 19 / 2);
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
    assert_eq!(comparison_pairs(&sizes, 5).len(), 5);
    assert!(comparison_pairs(&sizes[..1], 10).is_empty());
}

#[test]
fn near_hash_pairs_stop_at_the_budget() {
    let hashes = vec![Some(0u64); 1000];
    assert_eq!(near_hash_pairs(&hashes, 7).len(), 7);
    assert_eq!(near_hash_pairs(&hashes[..3], 7), [(0, 1), (0, 2), (1, 2)]);
}

#[test]
fn scan_options_are_validated() {
    assert!(Options::parse(&json!({"pixelThreshold": 2})).is_err());
    assert!(Options::parse(&json!({"mediaType": "AUDIO"})).is_err());
    assert!(Options::parse(&json!({"maxComparisons": 0})).is_err());
    let options = Options::parse(&json!({"mediaType": "VIDEO", "sampleSize": 32})).unwrap();
    assert_eq!(
        (options.media_type, options.sample_size),
        (Some("VIDEO"), 32)
    );
}

#[tokio::test]
async fn a_picture_known_only_from_sync_matches_through_its_thumbnail_once_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let (root, thumbnails) = (db.library().root.clone(), db.library().thumbnails.clone());
    std::fs::create_dir_all(&thumbnails).unwrap();
    let ffmpeg = |args: &[&str], out: &Path| {
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .args(["-frames:v", "1"])
            .arg(out)
            .status()
            .unwrap();
        assert!(status.success());
    };
    ffmpeg(
        &["-f", "lavfi", "-i", "testsrc=s=640x480"],
        &root.join("here.png"),
    );
    let here = root.join("here.png").to_string_lossy().into_owned();
    // The other device's copy is a JPEG: only its 320px thumbnail came through sync.
    ffmpeg(
        &["-i", &here, "-vf", "scale=320:240", "-q:v", "6"],
        &thumbnails.join("away.jpg"),
    );
    // A strip's thumbnail is only its top, so it must not match even when it looks the same.
    std::fs::copy(
        thumbnails.join("away.jpg"),
        thumbnails.join("strip-crop.jpg"),
    )
    .unwrap();
    crate::library::scan(&db).await.unwrap();
    let thumb = |name: &str| thumbnails.join(name).to_string_lossy().into_owned();
    let (away, strip) = (thumb("away.jpg"), thumb("strip-crop.jpg"));
    db.call(move |c| {
        let folder: String = c.query_row("SELECT id FROM library_folders LIMIT 1", [], |r| r.get(0))?;
        for (id, path) in [("away", away), ("strip", strip)] {
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,width,height,thumb_path,created_at,updated_at) VALUES (?1,?2,'REMOTE',?1 || '.jpg',900,{NOW},?1 || '-sha','IMAGE',640,480,?3,{NOW},{NOW})"), params![id, folder, path])?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let (options, cancel) = (Options::default(), AtomicBool::new(false));
    let scan = || find(&db, &options, |_| {}, &cancel);

    assert_eq!(scan().await.unwrap()["groups"], json!([]));

    db.call(|c| crate::db::write_setting(c, THUMBNAILS_KEY, &json!({"enabled": true})))
        .await
        .unwrap();
    let result = scan().await.unwrap();
    let groups = result["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{result}");
    let mut ids: Vec<&str> = groups[0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids.len(), 2, "{result}");
    assert!(ids.contains(&"away") && !ids.contains(&"strip"), "{result}");
}

#[tokio::test]
async fn a_copy_found_later_takes_the_date_of_the_oldest_copy() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let dates = db
        .call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"), [OWNER_ID])?;
            for (id, at, raised) in [
                ("old", "2026-01-01T00:00:00.000Z", None),
                ("new", "2026-12-06T09:45:00.000Z", None),
                ("readded", "2026-12-06T10:00:00.000Z", Some("2026-12-06T10:00:00.000Z")),
                ("other", "2026-12-06T11:00:00.000Z", None),
            ] {
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,width,height,gallery_at,raised_at,created_at,updated_at) VALUES (?1,'folder','LOCAL',?1,1,{NOW},?1,'IMAGE',10,10,?2,?3,{NOW},{NOW})"), params![id, at, raised])?;
            }
            let groups = [json!({"files": [{"id": "new"}, {"id": "old"}, {"id": "readded"}]})];
            date_copies(c, &groups)?;
            let mut s = c.prepare("SELECT id, gallery_at FROM files ORDER BY id")?;
            let rows = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .unwrap();
    assert_eq!(
        dates,
        [
            ("new".into(), "2026-01-01T00:00:00.000Z".into()),
            ("old".into(), "2026-01-01T00:00:00.000Z".into()),
            ("other".into(), "2026-12-06T11:00:00.000Z".into()),
            ("readded".into(), "2026-12-06T10:00:00.000Z".into()),
        ]
    );
}

#[test]
fn a_png_and_a_jpeg_of_one_picture_at_one_size_are_copies_and_a_retouch_is_not() {
    let candidate = |id: &str| Candidate {
        id: id.into(),
        folder: "folder".into(),
        sha256: id.into(),
        kind: MediaKind::Image,
        size: 1,
        path: format!("/fixture/{id}"),
        duration_ms: None,
        width: 1000,
        height: 1000,
        phash: None,
        thumbnail: None,
        summary: json!({"id": id}),
    };
    let threshold = Options::default().pixel_threshold;
    let png = Signature::Image((0..9216).map(|i| (i % 200) as u8).collect());
    // A JPEG of it, measured on two library pictures: mean 0.0008, no sample over 3 levels off.
    let jpeg = Signature::Image(
        (0..9216)
            .map(|i| (i % 200) as u8 + if i % 4 == 0 { 1 } else { 0 })
            .collect(),
    );
    let (a, b) = (candidate("png"), candidate("jpeg"));
    assert!(compare(&png, &jpeg) > threshold);
    assert!(same_file_picture((&a, &png), (&b, &jpeg), threshold));
    let mut retouched: Vec<u8> = (0..9216).map(|i| (i % 200) as u8).collect();
    retouched[500] += 40;
    let retouched = Signature::Image(retouched);
    assert!(!same_file_picture((&a, &png), (&b, &retouched), threshold));
}

#[test]
fn clips_are_sampled_at_even_moments_and_lengths_match_within_two_percent() {
    assert_eq!(clip_moments(8.0, 3), vec![2.0, 4.0, 6.0]);
    assert_eq!(
        clip_moments(0.0, 3),
        vec![1.0],
        "an unknown length is sampled 1 s in"
    );
    assert_eq!(clip_moments(8.0, 0), vec![4.0]);
    assert!(close_durations(10_000, 9_800));
    assert!(close_durations(9_800, 10_000));
    assert!(!close_durations(10_000, 9_700));
}

#[tokio::test]
async fn counting_the_library_never_holds_the_connection_of_the_gallery() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let cancel = AtomicBool::new(false);
    db.assert_reads_in_background(find(&db, &Options::default(), |_| {}, &cancel))
        .await
        .unwrap();
}
