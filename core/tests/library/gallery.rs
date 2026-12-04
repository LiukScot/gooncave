//! Scanning into the Gallery, stars and the library version.

use super::*;

#[tokio::test]
async fn scanned_files_appear_in_the_gallery_with_thumbnails() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;

    let folders = server.idle_folders().await;
    assert_eq!(folders.len(), 2);
    assert_eq!(
        server.get("/library/progress").await,
        (
            StatusCode::OK,
            json!({"scanning": false, "files": 4, "found": 4, "waiting": 0,
                "waitingFor": {"missingFiles": 0, "missingSites": 0, "other": 0}})
        )
    );

    let files = server.files("?sort=mtime_asc").await;
    let names: Vec<_> = files.iter().map(name).collect();
    assert_eq!(names, ["strip.png", "clip.mp4", "photo.jpg", "loop.gif"]);
    let by_name = |wanted: &str| {
        files
            .iter()
            .find(|file| name(file) == wanted)
            .unwrap()
            .clone()
    };

    let photo = by_name("photo.jpg");
    assert_eq!(
        (photo["width"].as_i64(), photo["height"].as_i64()),
        (Some(100), Some(200))
    );
    assert_eq!(photo["phash"].as_str().unwrap().len(), 16);
    assert_eq!(photo["mediaType"], "IMAGE");
    assert_eq!(photo["stars"], 0);
    assert_eq!(photo["nextStarAt"], Value::Null);
    let clip = by_name("clip.mp4");
    assert_eq!(clip["mediaType"], "VIDEO");
    assert_eq!(clip["durationMs"], 2000);
    assert_eq!(clip["phash"], Value::Null);
    // Named for the middle-frame rule, so a scan can tell it from a tile taken 1 s in.
    assert!(clip["thumbUrl"].as_str().unwrap().ends_with("-picked.jpg"));
    assert!(by_name("strip.png")["thumbUrl"]
        .as_str()
        .unwrap()
        .ends_with("-crop.jpg"));
    assert!(by_name("loop.gif")["thumbUrl"]
        .as_str()
        .unwrap()
        .ends_with("-motion.jpg"));

    for file in &files {
        let thumb = file["thumbUrl"].as_str().unwrap();
        let response = server
            .client
            .get(format!("{}{thumb}", server.origin))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{thumb}");
        let expected = if thumb.ends_with(".webp") {
            "image/webp"
        } else {
            "image/jpeg"
        };
        assert_eq!(response.headers()["content-type"], expected);
        assert_eq!(
            response.headers()["cache-control"],
            "private, max-age=31536000, immutable"
        );
    }
    let (status, _) = server
        .get("/thumbnails/..%2F..%2Fdata%2Flibrary.sqlite")
        .await;
    assert_eq!(status, 404);

    let comics = folders
        .iter()
        .find(|folder| folder["path"].as_str().unwrap().ends_with("Comics"))
        .unwrap();
    let only_comics = server
        .files(&format!("?folderId={}", comics["id"].as_str().unwrap()))
        .await;
    assert_eq!(
        only_comics.iter().map(name).collect::<Vec<_>>(),
        ["strip.png"]
    );
    let videos = server.files("?mediaType=VIDEO").await;
    assert_eq!(videos.iter().map(name).collect::<Vec<_>>(), ["clip.mp4"]);
    let (_, page) = server.get("/files?sort=mtime_desc&limit=2&offset=1").await;
    assert_eq!(page["total"], 4);
    assert_eq!(
        page["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(name)
            .collect::<Vec<_>>(),
        ["photo.jpg", "clip.mp4"]
    );

    let shuffled = server.files("?sort=random&seed=abc").await;
    assert_eq!(server.files("?sort=random&seed=abc").await, shuffled);
    let mut paged = server.files("?sort=random&seed=abc&limit=2").await;
    paged.extend(server.files("?sort=random&seed=abc&limit=2&offset=2").await);
    assert_eq!(paged, shuffled);

    let (status, empty_search) = server.get("/files?tags=female").await;
    assert_eq!(status, 200);
    assert_eq!(empty_search, json!({"files": [], "total": 0}));
    assert_eq!(server.get("/files?sort=bogus").await.0, 400);
    assert_eq!(server.get("/files?limit=0").await.0, 400);

    let id = photo["id"].as_str().unwrap();
    let (status, tags) = server.get(&format!("/files/{id}/tags")).await;
    assert_eq!(status, 200);
    assert_eq!(
        tags,
        json!({"tags": [], "implied": [], "favoriteSources": [], "favoriteSourceLinks": []})
    );
    for (panel, expected) in [
        ("relations", json!({"posts": []})),
        ("pools", json!({"pools": []})),
        ("source-text", json!({"sources": []})),
        (
            "providers",
            json!({"providers": [], "nextSearch": {"state": "off"}}),
        ),
    ] {
        let (status, body) = server.get(&format!("/files/{id}/{panel}")).await;
        assert_eq!((status, body), (StatusCode::OK, expected), "{panel}");
    }
    assert_eq!(server.get("/files/missing/tags").await.0, 404);
    let (status, body) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{id}/tags/refresh"),
            json!({}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["job"]["fileId"], id);
    assert_eq!(body["job"]["status"], "done");
    assert_eq!(body["updated"], 0);
    server.stop().await;
}

#[tokio::test]
async fn stars_respect_the_floor_and_the_daily_cooldown() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    let files = server.files("?sort=mtime_asc").await;
    let (first, second) = (
        files[0]["id"].as_str().unwrap(),
        files[1]["id"].as_str().unwrap(),
    );

    let (status, body) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{second}/star"),
            json!({"value": -1}),
        )
        .await;
    assert_eq!(status, 409);
    assert_eq!(body["error"], "This file has no star to take back.");
    let (status, body) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{second}/star"),
            json!({"value": 1}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(body["stars"], 1);
    let next = body["nextStarAt"].as_str().unwrap().to_owned();
    let (status, body) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{second}/star"),
            json!({"value": 1}),
        )
        .await;
    assert_eq!(status, 409);
    assert_eq!(
        body["error"],
        "This file already got a star in the last 24 hours."
    );
    assert_eq!(
        (body["stars"].as_i64(), body["nextStarAt"].as_str()),
        (Some(1), Some(next.as_str()))
    );
    let (status, _) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{first}/star"),
            json!({"value": 2}),
        )
        .await;
    assert_eq!(status, 400);
    assert_eq!(
        server
            .send(
                reqwest::Method::POST,
                "/files/missing/star",
                json!({"value": 1})
            )
            .await
            .0,
        404
    );

    tokio::time::sleep(Duration::from_millis(5)).await;
    let (status, _) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{first}/star"),
            json!({"value": 1}),
        )
        .await;
    assert_eq!(status, 200);

    // Equal scores: the file that reached the score first ranks first.
    let rated = server.files("?sort=rated").await;
    assert_eq!(
        (&rated[0]["id"], &rated[1]["id"]),
        (&json!(second), &json!(first))
    );
    assert_eq!(rated[0]["stars"], 1);
    assert_eq!(rated[0]["nextStarAt"], next);
    server.stop().await;
}

#[tokio::test]
async fn the_library_version_moves_with_gallery_writes_only() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database).await;
    let version = || async { server.get("/library/version").await.1["version"].clone() };
    let file = server.files("?sort=mtime_asc").await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let before = version().await;
    let (status, _) = server
        .send(
            reqwest::Method::POST,
            "/read-marks",
            json!({"scope": "post", "keys": ["a:1"]}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        version().await,
        before,
        "a read mark is not shown in the gallery"
    );

    let (status, _) = server
        .send(
            reqwest::Method::POST,
            &format!("/files/{file}/star"),
            json!({"value": 1}),
        )
        .await;
    assert_eq!(status, 200);
    assert_ne!(version().await, before, "a star changes what a card shows");
}

#[tokio::test]
async fn deleting_and_rescanning_keep_rows_in_step_with_the_disk() {
    let library = library();
    let database = Database::open(&library.data, &library.root).unwrap();
    library::scan(&database).await.unwrap();
    let server = Running::start(database.clone()).await;
    let files = server.files("?sort=mtime_asc").await;
    let photo = files.iter().find(|file| name(file) == "photo.jpg").unwrap();
    let id = photo["id"].as_str().unwrap();
    let thumb = PathBuf::from(photo["thumbPath"].as_str().unwrap());
    assert!(thumb.is_file());
    let strip = files.iter().find(|file| name(file) == "strip.png").unwrap();
    let (status, _) = server
        .send(
            reqwest::Method::POST,
            "/read-marks",
            json!({"scope": "file", "keys": [id, strip["id"]]}),
        )
        .await;
    assert_eq!(status, 200);

    let (status, _) = server
        .send(
            reqwest::Method::PUT,
            "/trash/settings",
            json!({"enabled": false}),
        )
        .await;
    assert_eq!(status, 200);
    let (status, body) = server
        .send(
            reqwest::Method::DELETE,
            &format!("/files/{id}"),
            Value::Null,
        )
        .await;
    assert_eq!(
        (status, body),
        (StatusCode::OK, json!({"status": "deleted"}))
    );
    assert!(!library.root.join("photo.jpg").exists());
    assert!(!thumb.exists());
    assert_eq!(server.files("").await.len(), 3);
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
    let marks = database
        .call(|connection| {
            Ok(connection.query_row(
                "SELECT count(*) FROM read_marks WHERE scope = 'file'",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(marks, 1);

    // Unchanged files keep their row; files and subfolders removed on disk lose theirs.
    let clip = server.files("?mediaType=VIDEO").await[0].clone();
    std::fs::remove_dir_all(library.root.join("Comics")).unwrap();
    picture(&library.root.join("new.png"), "color=c=green:size=64x64");
    library::scan(&database).await.unwrap();
    let names: Vec<_> = server
        .files("?sort=mtime_asc")
        .await
        .iter()
        .map(name)
        .collect();
    assert_eq!(names, ["clip.mp4", "loop.gif", "new.png"]);
    let marks = database
        .call(|connection| {
            Ok(
                connection.query_row("SELECT count(*) FROM read_marks", [], |row| {
                    row.get::<_, i64>(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(
        marks, 0,
        "removing a subfolder drops the read marks of its files"
    );
    let rescanned = server.files("?mediaType=VIDEO").await[0].clone();
    assert_eq!(
        (&rescanned["id"], &rescanned["updatedAt"]),
        (&clip["id"], &clip["updatedAt"])
    );
    assert_eq!(
        server.get("/folders").await.1["folders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (status, body) = server
        .send(
            reqwest::Method::DELETE,
            &format!("/folders/{}", clip["folderId"].as_str().unwrap()),
            Value::Null,
        )
        .await;
    assert_eq!(status, 400, "{body}");
    server.stop().await;
}
