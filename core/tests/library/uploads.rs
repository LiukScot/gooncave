//! Uploads and device imports: names, duplicates, refused files and the trash.

use super::*;

#[tokio::test]
async fn uploads_import_media_refuse_disguised_files_and_rename_taken_names() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    let folders = server.get("/folders").await.1;
    let root = folders["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|folder| !folder["path"].as_str().unwrap().ends_with("Comics"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let source = library.data.join("upload.png");
    std::fs::create_dir_all(&library.data).unwrap();
    picture(&source, "color=c=yellow:size=50x40");
    let original_photo = std::fs::read(library.root.join("photo.jpg")).unwrap();
    let part =
        |name: &str, bytes: Vec<u8>| multipart::Part::bytes(bytes).file_name(name.to_owned());
    let form = multipart::Form::new()
        .part(
            "file",
            part("../fresh.png", std::fs::read(&source).unwrap()),
        )
        .part(
            "file",
            part("fake.jpg", b"<script>alert(1)</script>".to_vec()),
        )
        .part("file", part("photo.jpg", std::fs::read(&source).unwrap()))
        .part("file", part("raw.dng", b"raw".to_vec()));
    let response = server
        .client
        .post(format!("{}/folders/{root}/uploads", server.origin))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    // Uploads are imported in parallel, so only the sorted set of names is stable.
    let mut names: Vec<_> = body["uploaded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["fresh.png", "photo (2).jpg"]);
    let mut reasons: Vec<_> = body["rejected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["reason"].as_str().unwrap())
        .collect();
    // Content checks finish after the cheap name checks, so only the set is stable.
    reasons.sort_unstable();
    assert_eq!(
        reasons,
        [
            "File content does not match its extension",
            "RAW photos are not supported. Export the photo as JPEG and upload it again."
        ]
    );
    assert!(library.root.join("fresh.png").is_file());
    assert!(library.root.join("photo (2).jpg").is_file());
    assert_eq!(
        std::fs::read(library.root.join("photo.jpg")).unwrap(),
        original_photo
    );
    assert!(!library.root.join("fake.jpg").exists());
    let fresh = server
        .files("")
        .await
        .into_iter()
        .find(|file| name(file) == "fresh.png")
        .unwrap();
    assert_eq!(
        (fresh["width"].as_i64(), fresh["height"].as_i64()),
        (Some(50), Some(40))
    );
    assert!(fresh["thumbUrl"].is_string());
    server.stop().await;
}

#[tokio::test]
async fn a_file_added_from_the_device_with_a_taken_name_gets_a_number() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let original = std::fs::read(library.root.join("photo.jpg")).unwrap();
    let picked = library.data.join("picked").join("photo.jpg");
    std::fs::create_dir_all(picked.parent().unwrap()).unwrap();
    picture(&picked, "color=c=blue:size=30x20");

    let result = gooncave_core::files::import_paths(&database, vec![picked])
        .await
        .unwrap();

    assert_eq!(result["rejected"], json!([]));
    assert_eq!(result["uploaded"][0]["name"], "photo (2).jpg");
    assert!(library.root.join("photo (2).jpg").is_file());
    assert_eq!(
        std::fs::read(library.root.join("photo.jpg")).unwrap(),
        original
    );
}

#[tokio::test]
async fn identical_uploads_all_get_a_thumbnail() {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("library");
    let database = Database::open(&directory.path().join("data"), &root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    let folder = server.idle_folders().await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let source = directory.path().join("source.png");
    picture(&source, "color=c=green:size=64x64");
    let mut form = multipart::Form::new();
    for index in 0..8 {
        form = form.part(
            "file",
            multipart::Part::bytes(std::fs::read(&source).unwrap())
                .file_name(format!("copy-{index}.png")),
        );
    }
    let response = server
        .client
        .post(format!("{}/folders/{folder}/uploads", server.origin))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let files = server.files("").await;
    assert_eq!(files.len(), 8);
    for file in files {
        assert!(file["thumbPath"].is_string(), "{file}");
        assert!(Path::new(file["thumbPath"].as_str().unwrap()).is_file());
    }
    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn reimporting_a_trashed_video_makes_the_uploaded_file_visible() {
    for remote in [false, true] {
        for native in [false, true] {
            let library = library();
            let database = Database::open(&library.data, &library.root).unwrap();
            library::scan(&database).await.unwrap();
            let server = Running::start(database.clone()).await;
            server.idle_folders().await;
            let video = server.files("?mediaType=VIDEO").await.remove(0);
            let id = video["id"].as_str().unwrap().to_owned();
            let folder = video["folderId"].as_str().unwrap().to_owned();
            let original = library.root.join("clip.mp4");
            let picked = library.data.join("clip.mp4");
            std::fs::copy(&original, &picked).unwrap();
            assert_eq!(
                server
                    .send(
                        reqwest::Method::DELETE,
                        &format!("/files/{id}"),
                        Value::Null
                    )
                    .await
                    .0,
                200
            );
            library::scan(&database).await.unwrap();
            assert!(server.files(&format!("?fileId={id}")).await.is_empty());
            if remote {
                // A synced file can retain its metadata after its local original is freed.
                let lookup = id.clone();
                database.call(move |connection| {
                    connection.execute("UPDATE files SET location_type = 'REMOTE', path = 'synced-video.mp4' WHERE id = ?1", [lookup])?;
                    Ok(())
                }).await.unwrap();
                std::fs::remove_file(&original).unwrap();
            }
            let body = if native {
                gooncave_core::files::import_paths(&database, vec![picked])
                    .await
                    .unwrap()
            } else {
                server
                    .client
                    .post(format!("{}/folders/{folder}/uploads", server.origin))
                    .multipart(
                        multipart::Form::new().part(
                            "files",
                            multipart::Part::bytes(std::fs::read(picked).unwrap())
                                .file_name("clip.mp4"),
                        ),
                    )
                    .send()
                    .await
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap()
            };
            assert_eq!(body["rejected"], json!([]), "{body}");
            let uploaded = body["uploaded"][0]["fileId"].as_str().unwrap();
            assert_eq!(
                server.files(&format!("?fileId={uploaded}")).await.len(),
                1,
                "Successful upload must be visible: remote={remote}, native={native}, {body}"
            );
            if remote {
                assert_eq!(uploaded, id, "Reimport must keep the existing metadata");
            }
            assert_eq!(
                server
                    .client
                    .get(format!("{}/files/{uploaded}/content", server.origin))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
            server.stop().await;
        }
    }
}

#[tokio::test]
async fn a_failed_upload_leaves_the_trash_as_it_was() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let source = library.data.join("upload.png");
    picture(&source, "color=c=red:size=50x40");
    let bytes = std::fs::read(&source).unwrap();
    let sha: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let trashed = sha.clone();
    database
        .call(move |connection| {
            connection.execute(
                "INSERT INTO trash (sha256, trashed_at) VALUES (?1, '2026-01-01T00:00:00.000Z')",
                [&trashed],
            )?;
            connection.execute_batch(
                "CREATE TRIGGER refuse_files BEFORE INSERT ON files
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let server = Running::start(database.clone()).await;
    let folders = server.get("/folders").await.1;
    let root = folders["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|folder| !folder["path"].as_str().unwrap().ends_with("Comics"))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let form =
        multipart::Form::new().part("file", multipart::Part::bytes(bytes).file_name("again.png"));
    let response = server
        .client
        .post(format!("{}/folders/{root}/uploads", server.origin))
        .multipart(form)
        .send()
        .await
        .unwrap();
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["uploaded"].as_array().unwrap().len(), 0, "{body}");
    assert_eq!(
        body["rejected"][0]["reason"],
        "GoonCave could not read this file"
    );
    let kept: i64 = database
        .call(move |connection| {
            Ok(connection.query_row(
                "SELECT COUNT(*) FROM trash WHERE sha256 = ?1",
                [&sha],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(kept, 1);
    server.stop().await;
}
