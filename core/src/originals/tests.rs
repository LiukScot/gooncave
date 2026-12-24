use super::*;
use crate::booru_http::allows_local_sites;

/// `REMOTE_MOTION` is shared by the whole test binary; tests that take its permits run one
/// at a time so they never see each other's.
static MOTION_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[test]
fn a_middle_frame_thumbnail_replaces_an_old_one_and_never_the_reverse() {
    let old = "abc.jpg".to_owned();
    let middle = "abc-middle.jpg".to_owned();
    assert!(replaces_thumbnail(&middle, Some(&old)));
    assert!(!replaces_thumbnail(&old, Some(&middle)));
    assert!(!replaces_thumbnail(&old, Some(&old)));
    assert!(replaces_thumbnail(&old, None));
    let picked = "abc-picked.jpg".to_owned();
    assert!(replaces_thumbnail(&picked, Some(&middle)));
    assert!(!replaces_thumbnail(&middle, Some(&picked)));
    assert_eq!(thumbnail_suffix("abc-middle.jpg", 3), Some("-middle.jpg"));
    let sha = "a".repeat(64);
    let listed = by_hash(vec![format!("{sha}-middle.jpg"), format!("{sha}.jpg")]);
    assert_eq!(listed[&sha], format!("{sha}-middle.jpg"));
}

#[test]
fn a_gif_poster_replaces_a_still_preview_so_the_tile_can_animate() {
    let motion = format!("abc{}", media::MOTION_POSTER_SUFFIX);
    // A booru's still preview, or one from an older version, came first.
    for still in ["abc.jpg", "abc-crop.jpg"] {
        assert!(
            replaces_thumbnail(&motion, Some(&still.to_owned())),
            "{still}"
        );
        assert!(!replaces_thumbnail(still, Some(&motion)), "{still}");
    }
    assert!(!replaces_thumbnail(&motion, Some(&motion)));
}

#[tokio::test]
async fn a_middle_frame_thumbnail_reaches_the_folder_and_the_other_devices() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    choose(&a, json!({"upload": true, "keepAll": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    let sha = a.value("SELECT sha256 FROM files").await.unwrap();
    let b = Device::open(&url, &[]).await;
    choose(&b, json!({"keepAll": false})).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    // The folder listing shows the original, so the file record applies.
    b.sync(Trigger::Full).await;
    previews(&b.db, true).await.unwrap();
    let old_on_b = b.value("SELECT thumb_path FROM files").await.unwrap();
    assert!(
        old_on_b.ends_with(&format!("{}.jpg", &sha[..12])),
        "{old_on_b}"
    );

    // Device A makes its thumbnail again under the middle-frame rule.
    let old_on_a = a.value("SELECT thumb_path FROM files").await.unwrap();
    let middle = old_on_a.replace(".jpg", media::MIDDLE_THUMB_SUFFIX);
    std::fs::rename(&old_on_a, &middle).unwrap();
    a.sql(&format!("UPDATE files SET thumb_path = '{middle}'"))
        .await;
    forget_listing(&a.db);
    pass(&a.db).await.unwrap();
    let thumbs: Vec<String> = dav
        .files()
        .into_keys()
        .filter(|path| path.starts_with("/dav/GoonCave/thumbnails/") && !path.ends_with('/'))
        .collect();
    assert_eq!(
        thumbs,
        [format!("/dav/GoonCave/thumbnails/{sha}-middle.jpg")],
        "the old thumbnail leaves the folder"
    );

    pass(&b.db).await.unwrap();
    previews(&b.db, true).await.unwrap();
    let new_on_b = b.value("SELECT thumb_path FROM files").await.unwrap();
    assert!(new_on_b.ends_with(media::MIDDLE_THUMB_SUFFIX), "{new_on_b}");
    assert!(Path::new(&new_on_b).is_file());
    assert!(!Path::new(&old_on_b).exists(), "the old one is deleted");
}

#[tokio::test]
async fn a_freed_favorite_video_says_when_its_site_is_not_answering() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/posts/{id}",
        get(|| async { axum::http::StatusCode::SERVICE_UNAVAILABLE }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (seeded, sha) = (base.clone(), "b".repeat(64));
    let row = sha.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            let (folder, directory) = synced_folder(c)?;
            let path = directory.join(&row).to_string_lossy().into_owned();
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,?2,'REMOTE',?3,1,{NOW},?1,'VIDEO',{NOW},{NOW})"), params![row, folder, path])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8',?2,{NOW},{NOW})"), params![OWNER_ID, path])?;
            Ok(())
        })
        .await
        .unwrap();
    let sites = vec![boorus::site(&db, "fixture".into()).await.unwrap().unwrap()];
    let more = site_previews(
        &db,
        &Transport {
            allow_loopback: true,
        },
        "REMOTE",
        async { Ok(sites) },
    )
    .await
    .unwrap();
    server.abort();
    assert!(!more, "one favorite waits: nothing to ask again at once");
    let problem = preview_problem(&sha).unwrap();
    assert!(
        problem
            .contains("Fixture did not give the preview: The site is offline or under maintenance"),
        "{problem}"
    );
}

#[tokio::test]
async fn previews_ask_again_at_once_while_untried_favorites_wait() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/posts/{id}",
        get(|| async { axum::http::StatusCode::NOT_FOUND }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let seeded = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            let (folder, directory) = synced_folder(c)?;
            for i in 0..SITE_PREVIEWS_PER_BATCH + 1 {
                let sha = format!("{:064x}", 0xd00d_0000_u64 + i as u64);
                let path = directory.join(&sha).to_string_lossy().into_owned();
                let remote_id = (100 + i).to_string();
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,?2,'REMOTE',?3,1,{NOW},?1,'IMAGE',{NOW},{NOW})"), params![sha, folder, path])?;
                c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"), params![OWNER_ID, remote_id, path])?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    let first = site_previews(
        &db,
        &Transport {
            allow_loopback: true,
        },
        "REMOTE",
        async { Ok(vec![site]) },
    )
    .await
    .unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    let second = site_previews(
        &db,
        &Transport {
            allow_loopback: true,
        },
        "REMOTE",
        async { Ok(vec![site]) },
    )
    .await
    .unwrap();
    server.abort();
    assert!(first, "the first batch leaves untried favorites waiting");
    assert!(!second, "the second batch has nothing left to ask at once");
}

#[tokio::test]
async fn a_sites_preview_becomes_a_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let picture = dir.path().join("sample.png");
    image::RgbImage::from_pixel(40, 30, image::Rgb([0, 0, 255]))
        .save(&picture)
        .unwrap();
    let png = std::fs::read(&picture).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/sample.png",
        get(move || async move { ([("content-type", "image/png")], png) }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let seeded = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), params![OWNER_ID, seeded])?;
            Ok(())
        })
        .await
        .unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    let made = preview_thumbnail(
        &Transport {
            allow_loopback: true,
        },
        &site,
        &format!("{base}/sample.png"),
        dir.path(),
        &"a".repeat(64),
    )
    .await
    .unwrap();
    server.abort();
    assert!(made.exists());
}
use crate::sync::{
    tests::{fixtures, serve, Device},
    Trigger,
};

async fn choose(device: &Device, value: Value) {
    device
        .db
        .call(move |c| write_setting(c, SETTINGS_KEY, &value))
        .await
        .unwrap();
}

async fn count(device: &Device, query: &str) -> String {
    device.value(query).await.unwrap_or_default()
}

/// Every record in the folder: the full file and the changes beside it.
fn folder_snapshot(dav: &crate::sync::tests::Dav) -> String {
    use std::io::Read;
    let mut text = String::new();
    for (path, (bytes, _)) in dav.files() {
        if path.ends_with("/library.json.gz") || path.contains("/changes-") {
            flate2::read::GzDecoder::new(bytes.as_slice())
                .read_to_string(&mut text)
                .unwrap();
        }
    }
    text
}

#[tokio::test]
async fn a_file_deleted_from_disk_does_not_stop_the_other_uploads() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("gone.png", &files.first), ("kept.png", &files.second)],
    )
    .await;
    let (root, path) = (
            a.value("SELECT folders.path FROM files f JOIN folders ON folders.id = f.folder_id WHERE f.path LIKE '%gone.png'").await.unwrap(),
            a.value("SELECT path FROM files WHERE path LIKE '%gone.png'").await.unwrap(),
        );
    std::fs::remove_file(
        a.db.library()
            .resolve_file(Path::new(&root), Path::new(&path))
            .unwrap(),
    )
    .unwrap();
    let gone = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%gone.png'")
        .await
        .unwrap();
    let kept = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%kept.png'")
        .await
        .unwrap();
    choose(&a, json!({"upload": true})).await;

    pass(&a.db).await.unwrap();

    assert!(
        dav.files().keys().any(|key| key.contains(&kept)),
        "the other file reached the folder"
    );
    assert!(
        !dav.files().keys().any(|key| key.contains(&gone)),
        "nothing of the deleted file reached the folder"
    );
}

#[tokio::test]
async fn a_file_the_folder_refuses_does_not_stop_the_others() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    let refused = a.value("SELECT MIN(sha256) FROM files").await.unwrap();
    let other = a.value("SELECT MAX(sha256) FROM files").await.unwrap();
    dav.refuse(&refused);
    choose(&a, json!({"upload": true, "keepAll": false})).await;

    pass(&a.db).await.unwrap_err();
    pass(&a.db).await.unwrap_err();

    assert!(
        dav.files().keys().any(|key| key.contains(&other)),
        "the other file reached the folder"
    );
    assert_eq!(
        a.value("SELECT sha256 FROM files WHERE location_type = 'REMOTE'")
            .await
            .as_deref(),
        Some(other.as_str()),
        "only the uploaded file left this device"
    );
}

#[tokio::test]
async fn an_upload_that_fails_in_a_missing_folder_does_not_stop_the_others() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    let gone = a.value("SELECT MIN(sha256) FROM files").await.unwrap();
    let other = a.value("SELECT MAX(sha256) FROM files").await.unwrap();
    a.sql(&format!(
        "UPDATE files SET path = 'deleted/one.png' WHERE sha256 = '{gone}'"
    ))
    .await;
    choose(&a, json!({"upload": true, "keepAll": false})).await;

    pass(&a.db).await.unwrap();

    assert!(dav.files().keys().any(|key| key.contains(&other)));
    assert!(
        !dav.files().keys().any(|key| key.contains(&gone)),
        "nothing was uploaded for the missing file"
    );
}

#[tokio::test]
async fn a_thumbnail_the_folder_refuses_does_not_stop_the_others() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    choose(&a, json!({"upload": true, "keepAll": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    let b = Device::open(&url, &[]).await;
    choose(&b, json!({"keepAll": false})).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    let refused = b.value("SELECT MIN(sha256) FROM files").await.unwrap();
    dav.refuse(&format!("thumbnails/{refused}"));

    // The first failure may come before the others were tried.
    let _ = previews(&b.db, true).await;
    previews(&b.db, true)
        .await
        .expect("sites are asked for what the folder does not give");

    assert_eq!(
        count(
            &b,
            &format!(
                "SELECT CAST(count(*) AS TEXT) FROM files WHERE sha256 <> '{refused}' AND thumb_path IS NOT NULL"
            )
        )
        .await,
        "1"
    );
}

#[tokio::test]
async fn a_provider_only_gif_animates_from_an_existing_still_poster() {
    let _turns = MOTION_TESTS.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let gif = dir.path().join("loop.gif");
    let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
    for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
        encoder
            .encode_frame(image::Frame::from_parts(
                image::RgbaImage::from_pixel(32, 32, image::Rgba(color)),
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
    }
    drop(encoder);
    let sha = library::sha256_of(&gif).unwrap();
    let bytes = std::fs::read(&gif).unwrap();
    let size = i64::try_from(bytes.len()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/loop.GIF",
        get(move || async move { ([(axum::http::header::CONTENT_TYPE, "image/gif")], bytes) }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let poster = db.library().thumbnails.join(format!("{}.jpg", &sha[..12]));
    let video = poster.with_file_name(
        media::cached_motion_name(poster.file_name().unwrap().to_str().unwrap()).unwrap(),
    );
    std::fs::create_dir_all(&db.library().thumbnails).unwrap();
    std::fs::write(&poster, b"existing still poster").unwrap();
    let stored = poster.to_string_lossy().into_owned();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','https://fixture.example','fake-user','fake-key',0,1,0,0,{NOW},{NOW})"), [OWNER_ID])?;
            let (folder, directory) = synced_folder(c)?;
            let path = directory.join(&sha).to_string_lossy().into_owned();
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,thumb_path,created_at,updated_at) VALUES (?1,?2,'REMOTE',?3,?4,{NOW},?1,'IMAGE',?5,{NOW},{NOW})"), params![sha, folder, path, size, stored])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,file_url,created_at,updated_at) VALUES (?1,'fixture','8',?2,?3,{NOW},{NOW})"), params![OWNER_ID, path, format!("{base}/loop.GIF?download=1")])?;
            Ok(())
        }).await.unwrap();
    use tower::ServiceExt;
    let response = crate::files::routes()
        .with_state(db.clone())
        .oneshot(
            axum::http::Request::get("/files")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(response.status().is_success());
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let gallery: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(gallery["files"][0]["providerGif"], true);
    let made = make_remote_motion(
        &db,
        &poster,
        &video,
        &Transport {
            allow_loopback: true,
        },
    )
    .await
    .unwrap();
    server.abort();
    assert!(made && video.is_file());
    assert_eq!(std::fs::read(&poster).unwrap(), b"existing still poster");
    db.call(|c| {
        let (location, path): (String, String) =
            c.query_row("SELECT location_type, path FROM files", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        assert_eq!(location, "REMOTE");
        assert!(!Path::new(&path).exists());
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_gif_on_another_device_gets_its_animated_tile_from_the_folder() {
    let _turns = MOTION_TESTS.lock().await;
    let (url, _dav) = serve().await;
    let source = tempfile::tempdir().unwrap();
    let gif = source.path().join("loop.gif");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=10:duration=1",
        ])
        .arg(&gif)
        .status()
        .unwrap();
    assert!(made.success());
    let a = Device::open(&url, &[("loop.gif", &gif)]).await;
    choose(&a, json!({"upload": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    let b = Device::open(&url, &[]).await;
    choose(&b, json!({"keepAll": false})).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    previews(&b.db, true).await.unwrap();
    let poster = PathBuf::from(b.value("SELECT thumb_path FROM files").await.unwrap());
    let name = poster.file_name().unwrap().to_str().unwrap();
    assert!(name.ends_with(media::MOTION_POSTER_SUFFIX), "{name}");
    let video = poster.with_file_name(media::motion_thumbnail_name(name).unwrap());
    assert!(!video.exists(), "the folder carries only the poster");

    // A tile scrolled past cancels its request: queued or midway, it makes nothing and
    // frees its turn for the tiles in view.
    let busy: Vec<_> = (0..2)
        .map(|_| REMOTE_MOTION.try_acquire().unwrap())
        .collect();
    let queued = tokio::time::timeout(
        Duration::from_millis(200),
        remote_motion(&b.db, &poster, &video),
    )
    .await;
    assert!(queued.is_err(), "the request waited for its turn");
    drop(busy);
    let abandoned = tokio::time::timeout(
        Duration::from_millis(1),
        remote_motion(&b.db, &poster, &video),
    )
    .await;
    assert!(abandoned.is_err(), "the request was abandoned midway");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!video.exists(), "a scrolled-past tile made its video");
    assert_eq!(
        REMOTE_MOTION.available_permits(),
        2,
        "a cancelled tile kept its turn"
    );

    assert!(remote_motion(&b.db, &poster, &video).await.unwrap());
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE"),
        "the original is not kept"
    );

    // Opening the GIF shows it without converting it first; its tile converts the copy that
    // is now on the device.
    std::fs::remove_file(&video).unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    fetch(&b.db, &id).await.unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
    assert!(!video.exists(), "opening waited for the tile's video");
    assert_eq!(
        b.value("SELECT thumb_path FROM files").await.as_deref(),
        poster.to_str(),
        "the tile can still animate"
    );
    assert!(remote_motion(&b.db, &poster, &video).await.unwrap());
    assert!(video.is_file());
}

#[tokio::test]
async fn a_file_that_is_not_synced_leaves_no_trace_until_its_original_is_uploaded() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open_unshared(&url, &[("private.png", &files.first)]).await;
    let sha = a.value("SELECT sha256 FROM files").await.unwrap();
    a.sql(&format!(
        "INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, 1, {NOW} FROM files"
    ))
    .await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    a.sync(Trigger::Full).await;
    assert!(
        !folder_snapshot(&dav).contains(&sha),
        "neither the file nor its vote reaches the folder"
    );

    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    assert_eq!(
        count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
        "0"
    );

    choose(&a, json!({"upload": true})).await;
    pass(&a.db).await.unwrap();
    a.sync(Trigger::Full).await;
    assert!(folder_snapshot(&dav).contains(&sha));

    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    previews(&b.db, true).await.unwrap();
    let thumb = b.value("SELECT thumb_path FROM files").await.unwrap();
    assert!(Path::new(&thumb).is_file(), "it shows with its thumbnail");
    assert_eq!(
        b.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("1")
    );
}

#[tokio::test]
async fn a_booru_favorite_shares_its_records_with_upload_off() {
    let (url, _dav) = serve().await;
    let files = fixtures();
    let a = Device::open_unshared(
        &url,
        &[("liked.png", &files.first), ("shared.png", &files.second)],
    )
    .await;
    a.sql(
        "INSERT INTO sync_folder_originals SELECT sha256 FROM files WHERE path LIKE '%shared.png'",
    )
    .await;
    a.sql(&format!(
            "INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at)
               VALUES ('fixture','{OWNER_ID}','Fixture','e621','https://booru.example',0,1,0,0,{NOW},{NOW})"
        ))
        .await;
    a.sync(Trigger::Full).await;
    let file_records = "SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE kind = 'file'";
    assert_eq!(count(&a, file_records).await, "1", "only the shared file");

    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
               SELECT '{OWNER_ID}', 'fixture', '1', path, {NOW}, {NOW} FROM files WHERE path LIKE '%liked.png'"
        ))
        .await;
    a.sync(Trigger::Change).await;
    assert_eq!(
        count(&a, file_records).await,
        "2",
        "becoming a favorite shares the file"
    );

    let liked = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%liked.png'")
        .await
        .unwrap();
    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value(&format!(
            "SELECT location_type FROM files WHERE sha256 = '{liked}'"
        ))
        .await
        .as_deref(),
        Some("REMOTE"),
        "the booru has the original, so the file shows"
    );
}

#[tokio::test]
async fn a_file_whose_original_no_device_can_give_leaves_the_gallery_until_it_can() {
    let (url, _dav) = serve().await;
    let files = fixtures();
    // An older app shares the records of a file it never uploads.
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    a.sync(Trigger::Full).await;
    let sha = a.value("SELECT sha256 FROM files").await.unwrap();

    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
        "0"
    );

    // A row an older version made before this check stays only while the folder lists it.
    b.sql(&format!(
        "INSERT INTO sync_folder_originals VALUES ('{sha}')"
    ))
    .await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
    // A favorite synced from a device that had no file names no hash.
    b.sql(
        r#"INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
                 VALUES ('favorite', '["fixture","2"]', '{"createdAt":"2026-01-01T00:00:00.000Z"}',
                         '2026-01-01T00:00:00.000Z', 1)"#,
    )
    .await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    assert_eq!(
        count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
        "0"
    );
    a.sync(Trigger::Full).await;
    assert_eq!(
        a.value("SELECT CAST(data IS NOT NULL AS TEXT) FROM sync_records WHERE kind = 'file'")
            .await
            .as_deref(),
        Some("1"),
        "leaving the gallery is not a deletion"
    );

    choose(&a, json!({"upload": true})).await;
    pass(&a.db).await.unwrap();
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
}

#[tokio::test]
async fn a_file_from_another_device_shows_then_opens_from_the_sync_folder() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    choose(&a, json!({"upload": true, "keepAll": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    let sha = a.value("SELECT sha256 FROM files").await.unwrap();
    let stored = dav.files();
    assert_eq!(
        stored[&format!("/dav/GoonCave/media/{sha}.png")].0,
        std::fs::read(&files.first).unwrap()
    );
    assert!(
        stored
            .keys()
            .any(|path| path.starts_with(&format!("/dav/GoonCave/thumbnails/{sha}"))),
        "{:?}",
        stored.keys()
    );

    let b = Device::open(&url, &[]).await;
    choose(&b, json!({"keepAll": false})).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    // The folder listing shows the original, so the file record applies.
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE"),
        "Keep nothing downloads nothing in the background"
    );
    previews(&b.db, true).await.unwrap();
    let thumb = b.value("SELECT thumb_path FROM files").await.unwrap();
    assert!(
        Path::new(&thumb).is_file(),
        "the thumbnail comes from the folder"
    );

    let id = b.value("SELECT id FROM files").await.unwrap();
    fetch(&b.db, &id).await.unwrap();
    let path = b
        .value("SELECT path FROM files WHERE location_type = 'LOCAL'")
        .await
        .unwrap();
    assert!(path.ends_with(&format!("{SYNCED_DIR}/{sha}.png")), "{path}");
    assert_eq!(
        std::fs::read(&path).unwrap(),
        std::fs::read(&files.first).unwrap()
    );
    assert_eq!(
        count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
        "1"
    );
}

/// A server that takes connections and never answers, like a folder that cannot be reached.
async fn silent() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/dav", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    url
}

/// Makes the only file of `device` a favorite of post 7 on a local site, which serves
/// `picture`, or answers that the post is gone. With `removed`, the person removes the
/// favorite while the picture downloads.
async fn favorite_of_a_local_site(device: &Device, picture: Option<Vec<u8>>, removed: bool) {
    let db = device.db.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = match picture {
        Some(bytes) => {
            let post = json!({"post": {"id": 7, "file": {"url": format!("{base}/file.png"), "ext": "png"}, "tags": {}}});
            Router::new()
                .route("/posts/{id}", get(move || async move { Json(post) }))
                .route(
                    "/file.png",
                    get(move || async move {
                        if removed {
                            let writes = db.favorites.writes.lock();
                            let _writes = tokio::time::timeout(Duration::from_secs(5), writes)
                                .await
                                .expect("the download kept the favorites waiting");
                            db.call(|c| Ok(c.execute("DELETE FROM favorite_items", [])?))
                                .await
                                .unwrap();
                        }
                        bytes
                    }),
                )
        }
        None => Router::new(),
    };
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    device
            .sql(&format!(
                "INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at)
                   VALUES ('fixture','{OWNER_ID}','Fixture','e621','{base}','fake-user','fake-key',0,1,0,0,{NOW},{NOW});
                 INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at)
                   SELECT '{OWNER_ID}','fixture','7',path,{NOW},{NOW} FROM files"
            ))
            .await;
}

#[tokio::test]
async fn a_favorite_opens_from_its_site_while_the_sync_folder_does_not_answer() {
    if !allows_local_sites(
        "originals::tests::a_favorite_opens_from_its_site_while_the_sync_folder_does_not_answer",
    ) {
        return;
    }
    let files = fixtures();
    let b = Device::open(&silent().await, &[("one.png", &files.first)]).await;
    favorite_of_a_local_site(&b, Some(std::fs::read(&files.first).unwrap()), false).await;
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );

    tokio::time::timeout(FOLDER_ANSWER + Duration::from_secs(10), fetch(&b.db, &id))
        .await
        .expect("opening waited for the sync folder")
        .unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
}

/// How long opening a freed 12-megapixel favorite may take when its site answers at once: the
/// person waits this long for the full picture. On a desktop it takes about 40 ms; decoding the
/// picture again took 0.75 s.
const OPEN_FROM_SITE: Duration = Duration::from_millis(500);

#[tokio::test]
async fn a_freed_favorite_opens_from_its_site_without_a_sync_folder_in_time() {
    if !allows_local_sites(
        "originals::tests::a_freed_favorite_opens_from_its_site_without_a_sync_folder_in_time",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("photo.png");
    crate::sync::tests::picture(&photo, "testsrc2=s=4000x3000");
    let b = Device::open(&silent().await, &[("photo.png", &photo)]).await;
    b.sql("DELETE FROM user_settings WHERE key = 'sync.webdav'")
        .await;
    favorite_of_a_local_site(&b, Some(std::fs::read(&photo).unwrap()), false).await;
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );

    let started = std::time::Instant::now();
    fetch(&b.db, &id).await.unwrap();
    let took = started.elapsed();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
    assert!(
        took < OPEN_FROM_SITE,
        "opening a freed favorite took {took:?}, more than {OPEN_FROM_SITE:?}"
    );
}

/// Adds the site `name`, which serves `picture` as its post 7, and makes post 7 a favorite of the
/// only file of `device`. Returns how many times the picture was downloaded.
async fn favorite_on(
    device: &Device,
    name: &str,
    picture: Vec<u8>,
) -> Arc<std::sync::atomic::AtomicUsize> {
    let downloads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let post = json!({"post": {"id": 7, "file": {"url": format!("{base}/file.png"), "ext": "png"}, "tags": {}}});
    let counted = downloads.clone();
    let app = Router::new()
        .route("/posts/{id}", get(move || async move { Json(post) }))
        .route(
            "/file.png",
            get(move || async move {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                picture
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    device
        .sql(&format!(
            "INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at)
               VALUES ('{name}','{OWNER_ID}','{name}','e621','{base}','fake-user','fake-key',0,1,0,0,{NOW},{NOW});
             INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at)
               SELECT '{OWNER_ID}','{name}','7',path,{NOW},{NOW} FROM files"
        ))
        .await;
    downloads
}

#[tokio::test]
async fn an_online_only_favorite_opens_from_the_site_that_has_this_very_file() {
    if !allows_local_sites(
        "originals::tests::an_online_only_favorite_opens_from_the_site_that_has_this_very_file",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (small, large) = (dir.path().join("small.png"), dir.path().join("large.png"));
    crate::sync::tests::picture(&small, "testsrc=s=64x48");
    crate::sync::tests::picture(&large, "testsrc=s=128x96");
    let b = Device::open(&silent().await, &[("small.png", &small)]).await;
    b.sql("DELETE FROM user_settings WHERE key = 'sync.webdav'")
        .await;
    // The site listed first has a better file, which is a different file.
    let from_large = favorite_on(&b, "largesite", std::fs::read(&large).unwrap()).await;
    let from_small = favorite_on(&b, "smallsite", std::fs::read(&small).unwrap()).await;
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let (bytes, more) = (
        std::fs::metadata(&small).unwrap().len(),
        std::fs::metadata(&large).unwrap().len(),
    );
    // What the favorites sync recorded when it read both posts.
    b.sql(&format!(
        "INSERT INTO quality_checks (sha256, provider, remote_id, checked_at, outcome, announced) VALUES
           ('{sha}', 'largesite', '7', {NOW}, 'queued', '128x96 lossless {more}'),
           ('{sha}', 'smallsite', '7', {NOW}, 'not-better', '64x48 lossless {bytes}')"
    ))
    .await;
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();

    fetch(&b.db, &id).await.unwrap();

    use std::sync::atomic::Ordering::Relaxed;
    assert_eq!(
        (from_large.load(Relaxed), from_small.load(Relaxed)),
        (0, 1),
        "downloads from the site with another file and the one with this file"
    );
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
}

#[tokio::test]
async fn a_returning_original_whose_thumbnail_is_gone_gets_a_new_one() {
    if !allows_local_sites(
        "originals::tests::a_returning_original_whose_thumbnail_is_gone_gets_a_new_one",
    ) {
        return;
    }
    let files = fixtures();
    let b = Device::open(&silent().await, &[("one.png", &files.first)]).await;
    b.sql("DELETE FROM user_settings WHERE key = 'sync.webdav'")
        .await;
    favorite_of_a_local_site(&b, Some(std::fs::read(&files.first).unwrap()), false).await;
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();
    let thumb = b.value("SELECT thumb_path FROM files").await.unwrap();
    std::fs::remove_file(&thumb).unwrap();

    fetch(&b.db, &id).await.unwrap();
    let made = b.value("SELECT thumb_path FROM files").await.unwrap();
    assert!(Path::new(&made).is_file(), "{made} was not made again");
}

#[tokio::test]
async fn a_favorite_removed_while_its_original_downloads_stays_removed() {
    if !allows_local_sites(
        "originals::tests::a_favorite_removed_while_its_original_downloads_stays_removed",
    ) {
        return;
    }
    let files = fixtures();
    let b = Device::open(&silent().await, &[("one.png", &files.first)]).await;
    let picture = std::fs::read(&files.first).unwrap();
    favorite_of_a_local_site(&b, Some(picture.clone()), true).await;
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();
    b.sql("DELETE FROM sync_folder_originals").await;

    let mut opened = tokio::spawn({
        let (db, id) = (b.db.clone(), id.clone());
        async move { fetch(&db, &id).await }
    });
    // The site is asked first; the silent folder is then asked again without a limit.
    while b
        .value("SELECT remote_id FROM favorite_items")
        .await
        .is_some()
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(3), &mut opened).await;
    // It holds the file until the folder answers.
    opened.abort();
    let left = "SELECT location_type || ',' || (SELECT count(*) FROM favorite_items) FROM files";
    assert_eq!(b.value(left).await.as_deref(), Some("REMOTE,0"));

    // The same for a download the system made.
    let part = b.db.library().root.join(format!(".favorite-{sha}.png"));
    std::fs::write(&part, picture).unwrap();
    let key = format!("{FAVORITE_KEY}{sha}:fixture:7");
    transfer_finished(&b.db, &key, Outcome::Done(part.clone())).await;
    assert_eq!(b.value(left).await.as_deref(), Some("REMOTE,0"));
    assert!(!part.exists());
}

#[tokio::test]
async fn a_site_with_a_refused_address_does_not_stop_the_sync_folder() {
    let (url, _dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    choose(&a, json!({"upload": true, "keepAll": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();

    let b = Device::open(&url, &[("one.png", &files.first)]).await;
    favorite_of_a_local_site(&b, None, false).await;
    assert!(boorus::sites(&b.db).await.is_err());
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();

    fetch(&b.db, &id).await.unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
}

#[tokio::test]
async fn a_favorite_its_site_lost_still_opens_from_a_slow_sync_folder() {
    if !allows_local_sites(
        "originals::tests::a_favorite_its_site_lost_still_opens_from_a_slow_sync_folder",
    ) {
        return;
    }
    let (url, _dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    choose(&a, json!({"upload": true, "keepAll": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();

    // The folder takes longer to answer than a favorite waits for it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let slow = format!("http://{}/dav", listener.local_addr().unwrap());
    let target = url
        .trim_start_matches("http://")
        .trim_end_matches("/dav")
        .to_owned();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            let target = target.clone();
            tokio::spawn(async move {
                tokio::time::sleep(FOLDER_ANSWER + Duration::from_secs(1)).await;
                let mut to = tokio::net::TcpStream::connect(target).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
            });
        }
    });
    let b = Device::open(&slow, &[("one.png", &files.first)]).await;
    favorite_of_a_local_site(&b, None, false).await;
    let sha = b.value("SELECT sha256 FROM files").await.unwrap();
    let id = b.value("SELECT id FROM files").await.unwrap();
    free_space_of(&b.db, &Listing::default(), Some(&sha), true)
        .await
        .unwrap();

    fetch(&b.db, &id).await.unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
}

#[tokio::test]
async fn a_fetched_original_keeps_the_place_its_file_had_in_the_gallery() {
    let (url, _dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    choose(&a, json!({"upload": true, "keepAll": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();

    let b = Device::open(&url, &[]).await;
    choose(&b, json!({"keepAll": false})).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    // The folder listing shows the original, so the file record applies.
    b.sync(Trigger::Full).await;
    let old = "2020-01-02T03:04:05.678Z";
    b.sql(&format!("UPDATE files SET gallery_at = '{old}'"))
        .await;

    let id = b.value("SELECT id FROM files").await.unwrap();
    fetch(&b.db, &id).await.unwrap();
    assert_eq!(
        b.value("SELECT gallery_at FROM files").await.as_deref(),
        Some(old)
    );

    library::scan(&b.db).await.unwrap();
    assert_eq!(
        b.value("SELECT gallery_at FROM files").await.as_deref(),
        Some(old),
        "the next scan keeps its place"
    );
}

#[tokio::test]
async fn nothing_downloads_while_a_scan_may_still_find_the_originals() {
    let (url, _dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    choose(&a, json!({"upload": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();

    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    b.db.scan
        .running
        .store(true, std::sync::atomic::Ordering::Relaxed);
    pass(&b.db).await.unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );

    b.db.scan
        .running
        .store(false, std::sync::atomic::Ordering::Relaxed);
    pass(&b.db).await.unwrap();
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
}

#[tokio::test]
async fn keep_everything_downloads_in_the_background_and_refuses_a_damaged_copy() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    choose(&a, json!({"upload": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    let damaged = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%two.png'")
        .await
        .unwrap();
    dav.0
        .lock()
        .unwrap()
        .get_mut(&format!("/dav/GoonCave/media/{damaged}.png"))
        .unwrap()
        .0
        .truncate(10);

    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    // The folder listing shows the original, so the file record applies.
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    assert_eq!(
        b.value(&format!(
            "SELECT location_type FROM files WHERE sha256 = '{damaged}'"
        ))
        .await
        .as_deref(),
        Some("REMOTE"),
        "a damaged copy is not imported"
    );
    assert_eq!(
        b.value(&format!(
            "SELECT location_type FROM files WHERE sha256 <> '{damaged}'"
        ))
        .await
        .as_deref(),
        Some("LOCAL")
    );
    let id = b
        .value(&format!("SELECT id FROM files WHERE sha256 = '{damaged}'"))
        .await
        .unwrap();
    let error = fetch(&b.db, &id).await.unwrap_err().to_string();
    assert!(error.contains("damaged"), "{error}");

    // The device that uploaded it removes it, while this one still has the old listing.
    dav.0
        .lock()
        .unwrap()
        .remove(&format!("/dav/GoonCave/media/{damaged}.png"));
    let error = fetch(&b.db, &id).await.unwrap_err().to_string();
    assert!(error.contains("neither the sync folder"), "{error}");
    assert!(
        b.db.originals.listing.lock().unwrap().is_none(),
        "the next fetch lists the folder again"
    );

    // What this folder could not give says nothing about the next one.
    let failed = || b.db.originals.failed.lock().unwrap().contains(&damaged);
    assert!(failed());
    note_move(&b.db, &damaged, false);
    b.db.originals.leave_folder();
    assert!(!failed());
    assert!(b.db.originals.postponed.lock().unwrap().is_empty());
}

/// A backend that records what the core hands over, like the iPhone's background session.
#[derive(Default)]
struct Recorder {
    started: Mutex<Vec<(String, String, PathBuf)>>,
    cancelled: Mutex<Vec<String>>,
}

impl Transfers for Recorder {
    fn enqueue(&self, key: &str, url: &str, _: &[(String, String)], destination: &Path) {
        self.started
            .lock()
            .unwrap()
            .push((key.into(), url.into(), destination.into()));
    }

    fn cancel(&self, key: &str) {
        self.cancelled.lock().unwrap().push(key.into());
    }
}

/// Two files only the sync folder has, one of them damaged there, on a device that downloads
/// through `recorder`. Returns the device, the folder, and the good and the damaged SHA-256.
async fn waiting_downloads(
    recorder: &Arc<Recorder>,
) -> (Device, crate::sync::tests::Dav, String, String) {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    choose(&a, json!({"upload": true})).await;
    a.sync(Trigger::Full).await;
    pass(&a.db).await.unwrap();
    let sha = |name: &'static str| {
        let query = format!("SELECT sha256 FROM files WHERE path LIKE '%{name}'");
        let a = &a;
        async move { count(a, &query).await }
    };
    let (good, damaged) = (sha("one.png").await, sha("two.png").await);
    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    // The folder listing shows the original, so the file record applies.
    b.sync(Trigger::Full).await;
    transfers::use_fake(recorder.clone());
    pass(&b.db).await.unwrap();
    (b, dav, good, damaged)
}

#[tokio::test]
async fn the_system_downloads_the_originals_and_the_core_checks_each_file() {
    let recorder = Arc::new(Recorder::default());
    let (b, dav, good, damaged) = waiting_downloads(&recorder).await;
    let started = recorder.started.lock().unwrap().clone();
    assert_eq!(started.len(), 2, "both files go to the system");
    assert_eq!(
        count(
            &b,
            "SELECT CAST(count(*) AS TEXT) FROM files WHERE location_type = 'LOCAL'"
        )
        .await,
        "0",
        "the core downloads nothing itself"
    );
    // Another pass while the system downloads does not queue them again.
    pass(&b.db).await.unwrap();
    assert_eq!(recorder.started.lock().unwrap().len(), 2);

    for (key, url, destination) in started {
        let (sha, name) = if key == format!("folder:{good}") {
            (&good, "good")
        } else {
            assert_eq!(key, format!("folder:{damaged}"));
            (&damaged, "damaged")
        };
        assert!(
            url.ends_with(&format!("/dav/GoonCave/media/{sha}.png")),
            "{url}"
        );
        let mut bytes = dav.files()[&format!("/dav/GoonCave/media/{sha}.png")]
            .0
            .clone();
        if name == "damaged" {
            bytes.truncate(10);
        }
        std::fs::write(&destination, bytes).unwrap();
        transfers::finished(&b.db, &key, Outcome::Done(destination.clone())).await;
        assert!(!destination.exists(), "the part file never stays behind");
    }
    let location = |sha: &str| {
        let query = format!("SELECT location_type FROM files WHERE sha256 = '{sha}'");
        let b = &b;
        async move { b.value(&query).await }
    };
    assert_eq!(location(&good).await.as_deref(), Some("LOCAL"));
    assert_eq!(location(&damaged).await.as_deref(), Some("REMOTE"));
    // A file that failed is not asked again until the app restarts.
    pass(&b.db).await.unwrap();
    assert_eq!(recorder.started.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_download_whose_google_login_ended_starts_again_with_a_new_one() {
    let recorder = Arc::new(Recorder::default());
    let (b, _dav, good, damaged) = waiting_downloads(&recorder).await;
    let failed = |sha: &str| b.db.originals.failed.lock().unwrap().contains(sha);
    // A WebDAV login does not end by itself: the same one would be refused again.
    transfers::finished(&b.db, &format!("folder:{damaged}"), Outcome::Expired).await;
    assert!(failed(&damaged));

    crate::drive::tests::serve().await.join(&b).await;
    use futures_util::FutureExt;
    let woken = || b.db.originals.wake.notified().now_or_never().is_some();
    woken();
    transfers::finished(&b.db, &format!("folder:{good}"), Outcome::Expired).await;
    assert!(!failed(&good));
    assert!(!b.db.originals.enqueued.lock().unwrap().contains_key(&good));
    assert!(woken(), "the next batch starts while the app is suspended");

    let busy = || Outcome::Busy("The server answered 503.".into());
    transfers::finished(&b.db, &format!("folder:{good}"), busy()).await;
    assert!(!failed(&good));
    assert!(!woken(), "Google gets a pause before the next try");
}

#[tokio::test]
async fn a_drive_that_does_not_answer_does_not_mark_every_download_as_failed() {
    let recorder = Arc::new(Recorder::default());
    let (b, _dav, good, damaged) = waiting_downloads(&recorder).await;
    for sha in [&good, &damaged] {
        transfers::finished(&b.db, &format!("folder:{sha}"), Outcome::Cancelled).await;
    }
    let google = crate::drive::tests::serve().await;
    google.join(&b).await;
    google.revoke();
    assert!(super::queue::download(&b.db, true).await.is_err());
    assert!(b.db.originals.failed.lock().unwrap().is_empty());
}

/// Connects `device` to the WebDAV folder at `url`, as the settings page does.
async fn connect(device: &Device, url: &str) {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method("PUT")
        .uri("/sync/settings")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({"url": url, "username": "", "password": ""}).to_string(),
        ))
        .unwrap();
    let app = crate::sync::routes().with_state(device.db.clone());
    assert_eq!(app.oneshot(request).await.unwrap().status(), 200);
}

#[tokio::test]
async fn connecting_another_folder_stops_the_uploads_to_the_old_one() {
    // Takes connections and never answers.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let old = format!("http://{}/dav", silent.local_addr().unwrap());
    let (url, dav) = serve().await;
    let files = fixtures();
    let device = Device::open(&old, &[("a.png", &files.first)]).await;
    choose(&device, json!({"upload": true})).await;
    let worker = tokio::spawn(move_originals(device.db.clone()));
    let _held = silent.accept().await.unwrap();

    connect(&device, &url).await;
    let uploaded = async {
        while !dav.files().keys().any(|path| path.contains("/media/")) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), uploaded)
        .await
        .expect("the picture goes to the new folder");
    worker.abort();
}

#[tokio::test]
async fn a_download_the_system_still_runs_at_launch_is_not_started_again() {
    let recorder = Arc::new(Recorder::default());
    let (b, _dav, good, damaged) = waiting_downloads(&recorder).await;
    let started = recorder.started.lock().unwrap().clone();
    for key in started {
        transfers::finished(&b.db, &key.0, Outcome::Cancelled).await;
    }
    transfers::pending(&b.db, &[format!("folder:{good}")]);
    pass(&b.db).await.unwrap();
    let started = recorder.started.lock().unwrap().clone();
    assert_eq!(
        started.len(),
        3,
        "only the file the system lost starts again"
    );
    assert_eq!(started[2].0, format!("folder:{damaged}"));
}

#[tokio::test]
async fn a_file_no_longer_kept_is_taken_from_the_system() {
    let recorder = Arc::new(Recorder::default());
    let (b, _dav, ..) = waiting_downloads(&recorder).await;
    choose(&b, json!({"keepAll": false})).await;
    pass(&b.db).await.unwrap();
    assert_eq!(recorder.cancelled.lock().unwrap().len(), 2);
    // The system reports the cancellation: nothing is marked failed or installed.
    let started = recorder.started.lock().unwrap().clone();
    for (key, ..) in started {
        transfers::finished(&b.db, &key, Outcome::Cancelled).await;
    }
    assert!(b.db.originals.failed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn connecting_another_folder_takes_the_old_ones_downloads_from_the_system() {
    let recorder = Arc::new(Recorder::default());
    let (b, _dav, good, damaged) = waiting_downloads(&recorder).await;
    let favorite = format!("{}{good}:site:1", queue::FAVORITE_KEY);
    b.db.originals
        .enqueued
        .lock()
        .unwrap()
        .insert(good, favorite);
    let (url, _other) = serve().await;
    connect(&b, &url).await;
    assert_eq!(
        *recorder.cancelled.lock().unwrap(),
        [format!("folder:{damaged}")],
        "a download from a favorite's site goes on"
    );
}

#[tokio::test]
async fn a_full_device_stops_the_downloads_and_says_so_until_a_file_fits_again() {
    let recorder = Arc::new(Recorder::default());
    let (b, dav, ..) = waiting_downloads(&recorder).await;
    let started = recorder.started.lock().unwrap().clone();
    for (key, ..) in started {
        transfers::finished(&b.db, &key, Outcome::Full).await;
    }
    // A file the device had no room for is not marked failed, and one file is tried as a probe.
    let error = pass(&b.db).await.unwrap_err().to_string();
    assert!(error.contains("device is full"), "{error}");
    assert!(b.db.originals.failed.lock().unwrap().is_empty());
    let started = recorder.started.lock().unwrap().clone();
    assert_eq!(started.len(), 3, "a single probe after the failure");

    let (probe, _, destination) = started[2].clone();
    let sha = probe.strip_prefix("folder:").unwrap();
    let bytes = dav.files()[&format!("/dav/GoonCave/media/{sha}.png")]
        .0
        .clone();
    std::fs::write(&destination, bytes).unwrap();
    transfers::finished(&b.db, &probe, Outcome::Done(destination)).await;
    pass(&b.db).await.unwrap();
}

#[tokio::test]
async fn deleting_a_favorite_removes_it_from_the_booru_at_once_and_reports_a_refusal() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    // A local address: the core refuses to contact it, standing in for a booru that refuses.
    a.sql(&format!(
            "INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, username, api_key, is_preset, enabled, sort_order, site_reverse_sync_enabled, created_at, updated_at)
             VALUES ('booru', '{OWNER_ID}', 'Booru', 'e621', 'https://127.0.0.1', 'fake-user', 'fake-key', 0, 1, 0, 1, {NOW}, {NOW});
             INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'booru', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    let id = a.value("SELECT id FROM files").await.unwrap();
    assert!(
        delete(&a.db, &id).await.is_err(),
        "the booru is asked now, not when the trash empties"
    );
    assert_eq!(
        count(&a, "SELECT CAST(count(*) AS TEXT) FROM trash").await,
        "0"
    );
    assert_eq!(
        count(&a, "SELECT CAST(count(*) AS TEXT) FROM favorite_items").await,
        "1"
    );
}

#[tokio::test]
async fn a_deleted_file_waits_in_the_trash_on_every_device_then_goes_for_good() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    let b = Device::open(&url, &[("copy.png", &files.first)]).await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    let visible =
        "SELECT CAST(count(*) AS TEXT) FROM files WHERE sha256 NOT IN (SELECT sha256 FROM trash)";

    let id = a.value("SELECT id FROM files").await.unwrap();
    assert!(delete(&a.db, &id).await.unwrap());
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        count(&b, visible).await,
        "0",
        "the trash hides it everywhere"
    );
    let copy = b.db.library().root.join("copy.png");
    assert!(copy.is_file(), "the trash keeps the originals");

    let sha = a.value("SELECT sha256 FROM files").await.unwrap();
    b.sql(&format!("DELETE FROM trash WHERE sha256 = '{sha}'"))
        .await;
    b.sync(Trigger::Change).await;
    a.sync(Trigger::Full).await;
    assert_eq!(
        count(&a, visible).await,
        "1",
        "a restore reaches every device"
    );

    assert!(delete(&a.db, &id).await.unwrap());
    a.sql("UPDATE trash SET trashed_at = '2000-01-01T00:00:00.000Z'")
        .await;
    a.sync(Trigger::Change).await;
    pass(&a.db).await.unwrap();
    assert!(!a.db.library().root.join("one.png").exists());
    b.sync(Trigger::Full).await;
    pass(&b.db).await.unwrap();
    assert!(!copy.exists(), "every device deletes its copy");
    b.sync(Trigger::Full).await;
    assert_eq!(
        count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
        "0",
        "a file deleted for good does not come back from records"
    );
    assert!(
        restore(State(a.db.clone()), UrlPath(sha.clone()))
            .await
            .is_err(),
        "a file deleted for good cannot be restored"
    );

    std::fs::copy(&files.first, &copy).unwrap();
    crate::library::scan(&b.db).await.unwrap();
    pass(&b.db).await.unwrap();
    assert!(
        copy.is_file(),
        "a new copy of a deleted file is not deleted again"
    );
    assert_eq!(count(&b, visible).await, "1", "and it shows in the gallery");
}

/// Records a full reading of the favorites of every site in use, `hours` ago.
async fn listed_lately(device: &Device, hours: u32) {
    device
        .sql(&format!(
            "INSERT OR REPLACE INTO favorite_listings (provider, completed_at)
             SELECT DISTINCT provider, strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-{hours} hours') FROM favorite_items"
        ))
        .await;
}

async fn free_preview(device: &Device) -> Value {
    let query = HashMap::from([("keepAll".to_owned(), "false".to_owned())]);
    let Json(change) = preview(State(device.db.clone()), Query(query))
        .await
        .unwrap();
    change
}

#[tokio::test]
async fn a_favorite_its_site_no_longer_has_stays_unless_the_sync_folder_holds_it() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open_unshared(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
        "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
         SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files;
         INSERT INTO missing_favorites (provider, remote_id, noticed_at) VALUES ('e621', '1', {NOW})"
    ))
    .await;
    listed_lately(&a, 1).await;
    let liked = a.db.library().root.join("liked.png");
    let change = free_preview(&a).await;
    assert_eq!(change["free"]["files"], 0);
    assert_eq!(change["staying"]["files"], 1);

    choose(&a, json!({"keepAll": false})).await;
    pass(&a.db).await.unwrap();
    let id = a.value("SELECT id FROM files").await.unwrap();
    free_imported_favorite(&a.db, &id).await.unwrap();
    assert!(liked.exists(), "nobody else has this file");

    // The first pass uploads it, the next one finds it in the folder.
    choose(&a, json!({"upload": true, "keepAll": false})).await;
    pass(&a.db).await.unwrap();
    pass(&a.db).await.unwrap();
    assert!(!liked.exists(), "the folder has a copy now");
}

#[tokio::test]
async fn a_favorite_stays_while_no_recent_sync_read_its_sites_list() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open_unshared(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
        "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
         SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
    ))
    .await;
    choose(&a, json!({"keepAll": false})).await;
    let liked = a.db.library().root.join("liked.png");
    pass(&a.db).await.unwrap();
    assert!(liked.exists(), "the list was never read");
    listed_lately(&a, LISTING_VOUCHES_HOURS + 1).await;
    pass(&a.db).await.unwrap();
    assert!(liked.exists(), "the list is too old");
    listed_lately(&a, LISTING_VOUCHES_HOURS - 1).await;
    pass(&a.db).await.unwrap();
    assert!(!liked.exists());
}

#[tokio::test]
async fn keeping_nothing_frees_booru_favorites_but_keeps_files_without_a_copy() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("liked.png", &files.first), ("mine.png", &files.second)],
    )
    .await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files WHERE path LIKE '%liked.png'"
        ))
        .await;
    listed_lately(&a, 1).await;
    choose(&a, json!({"keepAll": false})).await;
    pass(&a.db).await.unwrap();
    assert!(
        !a.db.library().root.join("liked.png").exists(),
        "the booru keeps a copy"
    );
    assert!(
        a.db.library().root.join("mine.png").exists(),
        "no copy anywhere else"
    );
    assert_eq!(
        a.value(
            "SELECT location_type FROM files f JOIN favorite_items fav ON fav.file_path = f.path"
        )
        .await
        .as_deref(),
        Some("REMOTE"),
        "the favorite follows the file"
    );
}

#[tokio::test]
async fn the_settings_load_before_the_first_pass_reports_a_status() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let Json(settings) = get_settings(State(a.db.clone())).await.unwrap();
    assert!(settings["status"].is_object(), "{settings}");
}

#[tokio::test]
async fn a_file_no_longer_kept_leaves_at_the_next_clean_up_even_when_opened() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    listed_lately(&a, 1).await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();
    a.db.originals.opened(&id);
    let unkeep = put_keep(
        State(a.db.clone()),
        axum::extract::Path(id),
        axum::body::Bytes::from_static(br#"{"kept":false}"#),
    );
    assert!(unkeep.await.is_ok());
    pass(&a.db).await.unwrap();
    assert_eq!(
        a.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
}

#[tokio::test]
async fn a_file_downloaded_by_keeping_it_leaves_at_once_when_no_longer_kept() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    listed_lately(&a, 1).await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();
    let unkeep = |db: &Database, id: &str| {
        put_keep(
            State(db.clone()),
            axum::extract::Path(id.to_owned()),
            axum::body::Bytes::from_static(br#"{"kept":false}"#),
        )
    };

    a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 0 FROM files")
        .await;
    let Json(answer) = unkeep(&a.db, &id).await.unwrap();
    assert_eq!(
        answer["locationType"], "LOCAL",
        "it was here before it was kept"
    );

    a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 1 FROM files")
        .await;
    let Json(answer) = unkeep(&a.db, &id).await.unwrap();
    assert_eq!(
        answer["locationType"], "REMOTE",
        "this device had to download it"
    );
    assert!(!a.db.library().root.join("liked.png").exists());
}

#[tokio::test]
async fn letting_go_of_a_favorite_works_while_the_sync_folder_does_not_answer() {
    let files = fixtures();
    let a = Device::open("http://127.0.0.1:1/dav/", &[("liked.png", &files.first)]).await;
    a.sql(&format!(
        "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
         SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files;
         INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 1 FROM files"
    ))
    .await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();
    let Json(answer) = put_keep(
        State(a.db.clone()),
        axum::extract::Path(id),
        axum::body::Bytes::from_static(br#"{"kept":false}"#),
    )
    .await
    .unwrap();
    assert_eq!(answer, json!({"kept": false, "locationType": "LOCAL"}));
}

#[tokio::test]
async fn a_file_that_opening_downloaded_leaves_at_once_when_kept_and_then_no_longer_kept() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    listed_lately(&a, 1).await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();
    // Opening the file downloaded it: the file is local by the time the button is tapped.
    a.db.originals.opened(&id);
    a.db.originals.downloaded_by_opening(&id);
    let keep = |db: &Database, id: &str, kept: bool| {
        put_keep(
            State(db.clone()),
            axum::extract::Path(id.to_owned()),
            axum::body::Bytes::from(json!({"kept": kept}).to_string()),
        )
    };

    let _ = keep(&a.db, &id, true).await.unwrap();
    let Json(answer) = keep(&a.db, &id, false).await.unwrap();
    assert_eq!(answer["locationType"], "REMOTE");
    assert!(!a.db.library().root.join("liked.png").exists());
}

#[tokio::test]
async fn a_favorite_the_sync_downloaded_leaves_unless_the_device_keeps_every_file() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    let id = a.value("SELECT id FROM files").await.unwrap();

    choose(&a, json!({"keepAll": true})).await;
    free_imported_favorite(&a.db, &id).await.unwrap();
    assert!(a.db.library().root.join("liked.png").exists());

    choose(&a, json!({"keepAll": false})).await;
    a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 0 FROM files")
        .await;
    free_imported_favorite(&a.db, &id).await.unwrap();
    assert!(
        a.db.library().root.join("liked.png").exists(),
        "a file the person keeps stays"
    );

    a.sql("DELETE FROM kept_files").await;
    free_imported_favorite(&a.db, &id).await.unwrap();
    assert!(!a.db.library().root.join("liked.png").exists());
    assert_eq!(
        a.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
}

#[tokio::test]
async fn freeing_a_favorite_does_not_wait_for_the_sync_folder() {
    let files = fixtures();
    let a = Device::open(&silent().await, &[("liked.png", &files.first)]).await;
    favorite_of_a_local_site(&a, None, false).await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();

    // The favorites sync frees each new favorite while openings wait for it to finish.
    tokio::time::timeout(Duration::from_secs(10), free_imported_favorite(&a.db, &id))
        .await
        .expect("freeing waited for the sync folder")
        .unwrap();
    assert_eq!(
        a.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
}

#[tokio::test]
async fn a_favorite_stays_on_the_device_while_a_scan_runs() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();

    let scanning = a.db.scan.lock.read().await;
    free_imported_favorite(&a.db, &id).await.unwrap();
    assert!(a.db.library().root.join("liked.png").exists());
    assert_eq!(
        a.value("SELECT location_type FROM files").await.as_deref(),
        Some("LOCAL")
    );
    drop(scanning);

    free_imported_favorite(&a.db, &id).await.unwrap();
    assert!(!a.db.library().root.join("liked.png").exists());
}

#[tokio::test]
async fn closing_a_file_frees_the_original_that_opening_it_downloaded_unless_kept() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("liked.png", &files.first)]).await;
    a.sql(&format!(
            "INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at)
             SELECT '{OWNER_ID}', 'e621', '1', path, {NOW}, {NOW} FROM files"
        ))
        .await;
    choose(&a, json!({"keepAll": false})).await;
    let id = a.value("SELECT id FROM files").await.unwrap();
    let close = |db: &Database, id: &str| {
        release_opened(State(db.clone()), axum::extract::Path(id.to_owned()))
    };

    a.db.originals.opened(&id);
    close(&a.db, &id).await.unwrap();
    pass(&a.db).await.unwrap();
    assert!(
        a.db.library().root.join("liked.png").exists(),
        "a file that was already here keeps the grace of its last opening"
    );

    a.db.originals.opened(&id);
    a.db.originals.downloaded_by_opening(&id);
    a.sql("INSERT INTO kept_files (sha256, downloaded) SELECT sha256, 0 FROM files")
        .await;
    close(&a.db, &id).await.unwrap();
    assert!(
        a.db.library().root.join("liked.png").exists(),
        "a kept file stays"
    );

    a.sql("DELETE FROM kept_files").await;
    a.db.originals.opened(&id);
    a.db.originals.downloaded_by_opening(&id);
    close(&a.db, &id).await.unwrap();
    assert!(!a.db.library().root.join("liked.png").exists());
    assert_eq!(
        a.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
}

#[tokio::test]
async fn a_device_that_keeps_nothing_frees_what_the_folder_holds_and_set_aside_records_return() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    a.sync(Trigger::Full).await;
    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    b.sql("DELETE FROM files; UPDATE sync_records SET applied = 2 WHERE kind = 'file'")
        .await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        count(&b, "SELECT CAST(count(*) AS TEXT) FROM files").await,
        "0"
    );

    choose(&a, json!({"upload": true})).await;
    pass(&a.db).await.unwrap();
    assert!(dav.files().keys().any(|path| path.contains("/media/")));
    choose(&b, json!({"keepAll": false})).await;
    pass(&b.db).await.unwrap();
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE"),
        "the folder's original brings the file back"
    );

    choose(&a, json!({"upload": true, "keepAll": false})).await;
    let opened = a.value("SELECT id FROM files").await.unwrap();
    a.db.originals.opened(&opened);
    pass(&a.db).await.unwrap();
    assert!(
        a.db.library().root.join("one.png").exists(),
        "a file just opened stays"
    );
    a.db.originals.opened.lock().unwrap().clear();
    a.sql("INSERT INTO kept_files (sha256) SELECT sha256 FROM files")
        .await;
    pass(&a.db).await.unwrap();
    assert!(
        a.db.library().root.join("one.png").exists(),
        "a file kept by hand stays"
    );
    a.sql("DELETE FROM kept_files").await;
    pass(&a.db).await.unwrap();
    assert!(
        !a.db.library().root.join("one.png").exists(),
        "the folder has it, so it leaves the device"
    );
    assert_eq!(
        a.value("SELECT location_type FROM files").await.as_deref(),
        Some("REMOTE")
    );
}

#[tokio::test]
async fn a_replaced_file_in_the_trash_leaves_the_favorites_on_the_sites() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let picture = db.library().root.join("old.png");
    let drawn = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=80x60",
            "-frames:v",
            "1",
            "-y",
        ])
        .arg(&picture)
        .status()
        .unwrap();
    assert!(drawn.success());
    crate::library::scan(&db).await.unwrap();
    let sha: String = db
        .call(|c| {
            // A site that cannot be reached: removing a favorite there fails.
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,site_reverse_sync_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621','https://unreachable.invalid',0,1,0,1,{NOW},{NOW})"), [OWNER_ID])?;
            let (sha, path): (String, String) =
                c.query_row("SELECT sha256, path FROM files", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            // Another device whose sync pass has not moved the favorite to the better copy yet.
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8',?2,{NOW},{NOW})"), params![OWNER_ID, path])?;
            c.execute(&format!("INSERT INTO trash (sha256, trashed_at) VALUES (?1, {NOW})"), [&sha])?;
            c.execute(&format!("INSERT INTO file_replacements (old_sha256, new_sha256, replaced_at) VALUES (?1, ?2, {NOW})"), params![sha, "b".repeat(64)])?;
            Ok(sha)
        })
        .await
        .unwrap();

    trash::unfavorite(&db, &sha).await.unwrap();
    trash::purge_one(&db, None, &sha).await.unwrap();

    let favorites: i64 = db
        .call(|c| Ok(c.query_row("SELECT count(*) FROM favorite_items", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(
        favorites, 1,
        "the favorite moves to the better copy, not off the site"
    );
    assert!(!picture.exists(), "the replaced file is deleted for good");
}
