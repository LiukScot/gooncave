//! Alone in its file: GOONCAVE_TEST_LOCAL_SITES is read once per process and lets every test in
//! it reach booru sites on this computer.

use axum::{http::HeaderMap, routing::get, Json, Router};
use gooncave_core::{
    db::Database,
    http::{Frontend, Server},
};
use serde_json::{json, Value};
use std::sync::Arc;

fn e621_post(id: u32, file: String, ext: &str, sample: String, preview: String) -> Value {
    json!({"id": id, "file": {"url": file, "ext": ext, "width": 40, "height": 30},
        "sample": {"url": sample}, "preview": {"url": preview},
        "score": {"total": 1}, "tags": {"general": ["x"]}, "pools": [], "relationships": {}})
}

#[tokio::test]
async fn explore_serves_signed_pictures_streams_video_ranges_and_refuses_the_rest() {
    std::env::set_var("GOONCAVE_TEST_LOCAL_SITES", "1");
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("sample.png");
    image::RgbImage::from_pixel(40, 30, image::Rgb([0, 0, 255]))
        .save(&picture)
        .unwrap();
    let png = std::fs::read(&picture).unwrap();
    let video: Vec<u8> = (0..=255).collect();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let posts = json!({"posts": [
        e621_post(1, format!("{base}/1.png"), "png", format!("{base}/1.png"), format!("{base}/1.png")),
        // The sample is the video, so its link goes through the core like every sample.
        e621_post(2, format!("{base}/2.webm"), "webm", format!("{base}/2.webm"), format!("{base}/1.png")),
        e621_post(3, format!("{base}/3.png"), "png", format!("{base}/3.png"), format!("{base}/3.png")),
    ]});
    let ranged = video.clone();
    let site = Router::new()
        .route("/posts.json", get(move || async move { Json(posts) }))
        .route(
            "/1.png",
            get(move || async move { ([("content-type", "image/png")], png) }),
        )
        .route(
            "/2.webm",
            get(move |headers: HeaderMap| async move {
                // Only the range form matters here: the core forwards the reader's Range header.
                assert_eq!(headers["range"], "bytes=0-9");
                (
                    axum::http::StatusCode::PARTIAL_CONTENT,
                    [
                        ("content-type", "video/webm".to_owned()),
                        ("content-range", "bytes 0-9/256".to_owned()),
                        ("accept-ranges", "bytes".to_owned()),
                    ],
                    ranged[..10].to_vec(),
                )
            }),
        )
        .route(
            "/3.png",
            get(|| async { ([("content-type", "text/html")], "<html></html>") }),
        );
    tokio::spawn(async move { axum::serve(listener, site).await.unwrap() });

    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let server = Server::bind(db, 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    let origin = server.origin.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let serving = tokio::spawn(server.serve(stopped));
    let client = reqwest::Client::new();

    let added: Value = client
        .post(format!("{origin}/booru-sites"))
        .json(&json!({"name": "Fixture", "engine": "e621", "baseUrl": base, "username": "fake-user", "apiKey": "fake-key"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let site_id = added["site"]["id"].as_str().unwrap().to_owned();
    let found: Value = client
        .get(format!("{origin}/explore/posts?sites={site_id}&sort=new"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let link = |remote: &str, field: &str| {
        let post = found["posts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|post| post["remoteId"] == remote)
            .unwrap_or_else(|| panic!("post {remote} missing from {found}"));
        let url = post[field].as_str().unwrap();
        if url.starts_with("http") {
            url.to_owned()
        } else {
            format!("{origin}{url}")
        }
    };

    // A picture comes back whole, marked as never changing, and is served again from the cache.
    for _ in 0..2 {
        let answer = client.get(link("1", "previewUrl")).send().await.unwrap();
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.headers()["content-type"], "image/png");
        assert!(answer.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("immutable"));
        assert_eq!(
            answer.bytes().await.unwrap().len(),
            std::fs::read(&picture).unwrap().len()
        );
    }

    // A video streams the range asked for, with the site's range headers.
    let answer = client
        .get(link("2", "sampleUrl"))
        .header("range", "bytes=0-9")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 206);
    assert_eq!(answer.headers()["content-range"], "bytes 0-9/256");
    assert_eq!(answer.headers()["content-disposition"], "inline");
    assert_eq!(answer.bytes().await.unwrap().as_ref(), &video[..10]);

    // A page where a picture should be is refused.
    let answer = client.get(link("3", "previewUrl")).send().await.unwrap();
    assert!(!answer.status().is_success());

    // A link whose signature was changed, or with no address, never reaches the site.
    let tampered = link("1", "previewUrl").replace("&s=", "&s=00");
    let answer = client.get(tampered).send().await.unwrap();
    assert!(answer.status().is_client_error());
    let answer = client
        .get(format!("{origin}/explore/media?siteId={site_id}&s=00"))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 400);

    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();
}
