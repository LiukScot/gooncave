//! Alone in its file: GOONCAVE_TEST_LOCAL_SITES is read once per process and lets every test in
//! it reach booru sites on this computer.

use axum::{routing::get, Json, Router};
use gooncave_core::{
    db::Database,
    http::{Frontend, Server},
};
use serde_json::{json, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[tokio::test]
async fn a_favorite_video_without_a_frame_gets_its_sites_preview_while_the_folder_is_down() {
    std::env::set_var("GOONCAVE_TEST_LOCAL_SITES", "1");
    let dir = tempfile::tempdir().unwrap();
    let (data, library) = (dir.path().join("data"), dir.path().join("library"));
    let picture = dir.path().join("sample.png");
    image::RgbImage::from_pixel(40, 30, image::Rgb([0, 0, 255]))
        .save(&picture)
        .unwrap();
    let png = std::fs::read(&picture).unwrap();
    // A WebM's header and nothing else: it is saved as a video, but no decoder makes a frame of
    // it, as with every WebM on iPhone.
    let mut video = b"\x1a\x45\xdf\xa3\x87\x42\x82\x84webm".to_vec();
    video.resize(300, 0);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let post = json!({"id": 8, "file": {"url": format!("{base}/8.webm"), "ext": "webm", "width": 40, "height": 30},
        "sample": {"url": format!("{base}/8.png")}, "preview": {"url": format!("{base}/8.png")},
        "score": {"total": 1}, "tags": {"general": ["x"]}, "pools": [], "relationships": {}});
    let site = Router::new()
        .route(
            "/favorites.json",
            axum::routing::post(|| async { Json(json!({})) }),
        )
        .route("/posts/8.json", get(move || async move { Json(post) }))
        .route("/8.webm", get(move || async move { video }))
        .route(
            "/8.png",
            get(move || async move { ([("content-type", "image/png")], png) }),
        );
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

    let db = Database::open(&data, &library).unwrap();
    // Nothing listens on this port any more, as when the sync folder cannot be reached.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let folder = json!({"url": format!("http://{}/dav/", closed.local_addr().unwrap()),
        "username": "fake-user", "password": "fake-password"});
    drop(closed);
    rusqlite::Connection::open(data.join("library.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO user_settings (user_id, key, value) SELECT id, 'sync.webdav', ?1 FROM users",
            [folder.to_string()],
        )
        .unwrap();
    let server = Server::bind(db, 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    let origin = server.origin.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let serving = tokio::spawn(server.serve(stopped));
    let client = reqwest::Client::new();
    let send = |path: &str, body: Value| client.post(format!("{origin}{path}")).json(&body).send();

    let added: Value = send(
        "/booru-sites",
        json!({"name": "Fixture", "engine": "e621", "baseUrl": base, "username": "fake-user", "apiKey": "fake-key"}),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let saved = send(
        "/explore/favorite",
        json!({"siteId": added["site"]["id"], "remoteId": "8"}),
    )
    .await
    .unwrap();
    let status = saved.status();
    assert!(
        status.is_success(),
        "{added} {}",
        saved.text().await.unwrap()
    );

    // Well under the minute between two rounds of previews: saving the favorite starts one.
    let deadline = Instant::now() + Duration::from_secs(20);
    let file = loop {
        let page: Value = client
            .get(format!("{origin}/files"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let file = page["files"][0].clone();
        if file["thumbUrl"].is_string() || Instant::now() > deadline {
            break file;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(file["locationType"], "LOCAL", "{file}");
    assert!(file["thumbUrl"].is_string(), "no preview: {file}");
    let preview = client
        .get(format!("{origin}{}", file["thumbUrl"].as_str().unwrap()))
        .send()
        .await
        .unwrap();
    assert!(preview.status().is_success());

    let _ = stop.send(());
    serving.await.unwrap().unwrap();
}
