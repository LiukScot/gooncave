//! Library roots: switching folders, replaced directories, symlinks and unreadable files.

use super::*;

#[tokio::test]
async fn reopening_with_another_library_folder_updates_the_profile() {
    let directory = TempDir::new().unwrap();
    let data = directory.path().join("data");
    let first = directory.path().join("first");
    let database = Database::open(&data, &first).unwrap();
    picture(&first.join("original.png"), "color=c=red:size=64x64");
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    server.idle_folders().await;
    let original = server.files("").await[0].clone();
    let id = original["id"].as_str().unwrap();
    assert_eq!(
        server
            .send(
                reqwest::Method::POST,
                &format!("/files/{id}/star"),
                json!({"value": 1})
            )
            .await
            .0,
        200
    );
    server.stop().await;
    let second = directory.path().join("second");
    let server = Running::start(Database::open(&data, &second).unwrap()).await;
    let (_, profile) = server.get("/device").await;
    assert_eq!(
        profile["user"]["libraryRoot"],
        second.canonicalize().unwrap().to_string_lossy().as_ref()
    );
    assert!(server.files("").await.is_empty());
    assert_eq!(
        server
            .client
            .get(format!(
                "{}{}",
                server.origin,
                original["thumbUrl"].as_str().unwrap()
            ))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        server
            .client
            .get(format!("{}/files/{id}/content", server.origin))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let response = server
        .client
        .post(format!(
            "{}/folders/{}/uploads",
            server.origin,
            original["folderId"].as_str().unwrap()
        ))
        .multipart(multipart::Form::new().part(
            "file",
            multipart::Part::bytes(b"x".to_vec()).file_name("new.png"),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    server.stop().await;
    let server = Running::start(Database::open(&data, &first).unwrap()).await;
    server.idle_folders().await;
    let restored = server.files("").await;
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["id"], original["id"]);
    assert_eq!(restored[0]["stars"], 1);
    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn library_boundaries_reject_replaced_directories_and_inactive_roots() {
    let directory = TempDir::new().unwrap();
    let data = directory.path().join("data");
    let root = directory.path().join("first");
    let nested = root.join("Comics");
    std::fs::create_dir_all(&nested).unwrap();
    picture(&nested.join("keep.png"), "color=c=blue:size=64x64");
    let database = Database::open(&data, &root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    server.idle_folders().await;
    let file = server.files("").await[0].clone();
    let id = file["id"].as_str().unwrap();
    let folder = file["folderId"].as_str().unwrap();
    let outside = directory.path().join("outside");
    std::fs::rename(&nested, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &nested).unwrap();
    let response = server
        .client
        .get(format!("{}/files/{id}/content", server.origin))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    server
        .send(
            reqwest::Method::PUT,
            "/trash/settings",
            json!({"enabled": false}),
        )
        .await;
    assert_eq!(
        server
            .send(
                reqwest::Method::DELETE,
                &format!("/files/{id}"),
                Value::Null
            )
            .await
            .0,
        400
    );
    assert!(outside.join("keep.png").exists());
    let response = server
        .client
        .post(format!("{}/folders/{folder}/uploads", server.origin))
        .multipart(
            multipart::Form::new().part(
                "file",
                multipart::Part::bytes(std::fs::read(outside.join("keep.png")).unwrap())
                    .file_name("new.png"),
            ),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert!(!outside.join("new.png").exists());
    server.stop().await;
    let second = directory.path().join("second");
    let server = Running::start(Database::open(&data, &second).unwrap()).await;
    server.idle_folders().await;
    assert!(server.files("").await.is_empty());
    assert_eq!(
        server
            .client
            .get(format!("{}/files/{id}/content", server.origin))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        server
            .send(
                reqwest::Method::DELETE,
                &format!("/files/{id}"),
                Value::Null
            )
            .await
            .0,
        404
    );
    assert_eq!(
        server
            .send(
                reqwest::Method::POST,
                &format!("/files/{id}/star"),
                json!({"value": 1})
            )
            .await
            .0,
        404
    );
    server.stop().await;
}

#[tokio::test]
async fn scanner_refuses_a_library_root_replaced_by_a_symlink() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("library");
    let database = Database::open(&directory.path().join("data"), &root).unwrap();
    library::scan(&database).await.unwrap();
    let outside = directory.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    picture(&outside.join("private.png"), "color=c=blue:size=64x64");
    std::fs::rename(&root, directory.path().join("original")).unwrap();
    std::os::unix::fs::symlink(&outside, &root).unwrap();
    assert!(library::scan(&database).await.is_err());
    let count = database
        .call(|connection| {
            Ok(connection
                .query_row("SELECT count(*) FROM files", [], |row| row.get::<_, i64>(0))?)
        })
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(outside.join("private.png").is_file());
}

#[tokio::test]
async fn an_unreadable_file_is_retried_once_per_run_not_on_every_scan() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("library");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("broken.mp4"), b"not a video").unwrap();
    let database = Database::open(&directory.path().join("data"), &root).unwrap();
    let updated =
        |database: Database| async move {
            database
                .call(|connection| {
                    Ok(connection.query_row(
                        "SELECT updated_at, thumb_path FROM files",
                        [],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
                    )?)
                })
                .await
                .unwrap()
        };
    library::scan(&database).await.unwrap();
    let first = updated(database.clone()).await;
    assert_eq!(first.1, None);
    tokio::time::sleep(Duration::from_millis(5)).await;
    library::scan(&database).await.unwrap();
    assert_eq!(updated(database.clone()).await, first);
}

#[tokio::test]
async fn scans_share_identical_thumbnails_bound_animations_and_register_new_subfolders() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("library");
    std::fs::create_dir_all(&root).unwrap();
    picture(&root.join("copy.png"), "color=c=purple:size=60x60");
    std::fs::copy(root.join("copy.png"), root.join("twin.png")).unwrap();
    picture(&root.join("tall.png"), "color=c=gray:size=400x700");
    // 130 frames, each far in colour from the one before, so no encoder merges them.
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=black:size=8x8:rate=10,geq=r='mod(N*97,256)':g='mod(N*53,256)':b=0",
            "-t",
            "13",
        ],
        &root.join("long.gif"),
    );
    let database = Database::open(&directory.path().join("data"), &root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database.clone()).await;
    let files = server.files("").await;
    let thumb = |wanted: &str| {
        PathBuf::from(
            files.iter().find(|file| name(file) == wanted).unwrap()["thumbPath"]
                .as_str()
                .unwrap(),
        )
    };

    let tall = thumb("tall.png");
    assert!(
        !tall.to_string_lossy().ends_with("-crop.jpg"),
        "{}",
        tall.display()
    );
    let preview = thumb("long.gif").with_extension("webm");
    let probe = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(preview)
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    assert_eq!(String::from_utf8(probe.stdout).unwrap().trim(), "120");

    let shared = thumb("twin.png");
    assert_eq!(thumb("copy.png"), shared);
    let copy = files.iter().find(|file| name(file) == "copy.png").unwrap();
    let (status, _) = server
        .send(
            reqwest::Method::DELETE,
            &format!("/files/{}", copy["id"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, 200);
    assert!(shared.is_file(), "the twin still uses the thumbnail");

    let old_tall = thumb("tall.png");
    picture(&root.join("tall.png"), "color=c=orange:size=400x700");
    set_mtime(&root.join("tall.png"), 9_000);
    library::scan(&database).await.unwrap();
    let rebuilt = server.files("").await;
    let tall = rebuilt
        .iter()
        .find(|file| name(file) == "tall.png")
        .unwrap();
    let new_tall = PathBuf::from(tall["thumbPath"].as_str().unwrap());
    assert_ne!(new_tall, old_tall);
    assert!(new_tall.is_file());
    assert!(
        !old_tall.exists(),
        "a rebuild removes the thumbnail it replaced"
    );

    // A stored thumbnail path is data: deleting the file must not delete what it points to.
    let outside = directory.path().join("precious.jpg");
    std::fs::write(&outside, b"keep me").unwrap();
    let stored = outside.to_string_lossy().into_owned();
    let tall_id = tall["id"].as_str().unwrap().to_owned();
    let row = tall_id.clone();
    database
        .call(move |connection| {
            connection.execute(
                "UPDATE files SET thumb_path = ?1 WHERE id = ?2",
                [&stored, &row],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _) = server
        .send(
            reqwest::Method::DELETE,
            &format!("/files/{tall_id}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, 200);
    assert!(outside.is_file());

    std::fs::create_dir(root.join("Later")).unwrap();
    library::scan(&database).await.unwrap();
    let folders = server.idle_folders().await;
    assert!(folders
        .iter()
        .any(|folder| folder["path"].as_str().unwrap().ends_with("Later")));

    let root_id = folders
        .iter()
        .find(|folder| !folder["path"].as_str().unwrap().ends_with("Later"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let upload = |folder: String, form: multipart::Form| {
        server
            .client
            .post(format!("{}/folders/{folder}/uploads", server.origin))
            .multipart(form)
            .send()
    };
    let empty = upload(root_id, multipart::Form::new().text("note", "no file"))
        .await
        .unwrap();
    assert_eq!(empty.status(), 400);
    let unknown = upload(
        "missing".into(),
        multipart::Form::new().part(
            "file",
            multipart::Part::bytes(b"x".to_vec()).file_name("a.png"),
        ),
    )
    .await
    .unwrap();
    assert_eq!(unknown.status(), 404);

    for _ in 0..2 {
        let (status, body) = server
            .send(
                reqwest::Method::POST,
                "/read-marks",
                json!({"scope": "post", "keys": ["a:1"]}),
            )
            .await;
        assert_eq!(status, 200, "re-marking a key must not collide: {body}");
    }
    server.stop().await;
}

#[tokio::test]
async fn a_file_removed_outside_the_app_answers_not_found() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    server.idle_folders().await;
    let files = server.files("").await;
    let id = |name: &str| {
        files
            .iter()
            .find(|file| file["path"].as_str().unwrap().ends_with(name))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (photo, strip) = (id("photo.jpg"), id("strip.png"));
    std::fs::remove_file(library.root.join("photo.jpg")).unwrap();
    std::fs::remove_dir_all(library.root.join("Comics")).unwrap();
    for id in [photo, strip] {
        let (status, body) = server.get(&format!("/files/{id}/content")).await;
        assert_eq!(status, 404, "{body}");
    }
    server.stop().await;
}
