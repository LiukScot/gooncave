
use super::*;

#[tokio::test]
async fn a_refusal_tells_the_client_it_may_retry() {
    let response = Error::Refused {
        code: "BOORU_CAPTCHA",
        message: "wait".into(),
    }
    .into_response();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        json!({"error": "wait", "code": "BOORU_CAPTCHA"})
    );
}
/// The iPhone app drops a server whose socket iOS took back and starts another; the workers of
/// the dropped one must stop, or every restart adds a second sync, tagger and originals worker.
#[tokio::test]
async fn a_dropped_server_stops_its_workers() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let server = Server::bind(db.clone(), 0, Frontend::Directory(dir.path().into()))
        .await
        .unwrap();
    let clones = || Arc::strong_count(&db.favorites);
    // Each worker holds its own copy of the database, and serve spawns them all at once.
    let before = clones();
    let (_shutdown, receiver) = oneshot::channel();
    let serving = tokio::spawn(server.serve(receiver));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while clones() <= before {
        assert!(
            std::time::Instant::now() < deadline,
            "the workers never started"
        );
        tokio::task::yield_now().await;
    }
    serving.abort();
    let _ = serving.await;
    while clones() > 1 {
        assert!(
            std::time::Instant::now() < deadline,
            "{} workers still run after the server was dropped",
            clones() - 1
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[test]
fn download_names_keep_unicode_and_cannot_break_the_header() {
    assert_eq!(
        attachment(std::path::Path::new("dir/é \"x\".png")),
        "attachment; filename=\"_ _x_.png\"; filename*=UTF-8''%C3%A9%20%22x%22.png"
    );
}
