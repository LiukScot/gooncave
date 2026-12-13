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
/// The app's site data is kept per origin, so a restart must come back on the same port.
#[tokio::test]
async fn the_local_port_is_saved_and_reused() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let picked = Server::bind(db.clone(), 0, Frontend::Directory(dir.path().into()))
        .await
        .unwrap();
    let saved = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT value FROM meta WHERE key = 'core.http_port'",
                [],
                |r| r.get::<_, String>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(picked.origin, format!("http://127.0.0.1:{saved}"));
    drop(picked);
    // A port below Linux's ephemeral range: once dropped, a port the system handed out could go
    // to another test's listener or connection before this test binds it again.
    let free = (0..10_000_u32)
        .map(|offset| (20_000 + (offset + std::process::id()) % 10_000) as u16)
        .find(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok())
        .unwrap();
    db.call(move |c| {
        Ok(c.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'core.http_port'",
            [free.to_string()],
        )?)
    })
    .await
    .unwrap();
    let bind = || Server::bind(db.clone(), 0, Frontend::Directory(dir.path().into()));
    // A process another test starts at this moment holds a copy of a just-closed listener until
    // it runs its program, so a port closed a moment ago may stay taken for that instant.
    let reopen = || async {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match bind().await {
                Err(Error::Storage(message))
                    if message.contains("in use") && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                other => break other.unwrap(),
            }
        }
    };
    let first = reopen().await;
    let origin = first.origin.clone();
    assert!(
        matches!(bind().await, Err(Error::Storage(message)) if message.contains("in use")),
        "a second copy must not take another port"
    );
    drop(first);
    assert_eq!(reopen().await.origin, origin);
    db.call(|c| Ok(c.execute("UPDATE meta SET value='0' WHERE key='core.http_port'", [])?))
        .await
        .unwrap();
    assert!(matches!(bind().await, Err(Error::Storage(message)) if message.contains("Invalid")));
}
#[tokio::test]
async fn the_app_pages_are_its_index_and_the_api_is_not_a_page() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "index").unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/app.js"), "script").unwrap();
    let frontend = Arc::new(Frontend::Directory(dir.path().into()));
    let get = |path: &str, method: &str| {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .body(axum::body::Body::empty())
            .unwrap();
        serve_frontend(frontend.clone(), request)
    };
    let text = |response: Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    };
    assert_eq!(text(get("/app/gallery", "GET").await).await, "index");
    assert_eq!(text(get("/assets/app.js", "GET").await).await, "script");
    assert_eq!(
        get("/app/gallery", "POST").await.status(),
        unavailable().await.into_response().status()
    );
    let embedded = Arc::new(Frontend::Embedded(Arc::new(|path: &str| {
        (path == "/assets/app.js").then(|| (b"embedded".to_vec(), "text/javascript".to_owned()))
    })));
    let request = |path: &str| {
        Request::builder()
            .uri(path)
            .body(axum::body::Body::empty())
            .unwrap()
    };
    assert_eq!(
        text(serve_frontend(embedded.clone(), request("/assets/app.js")).await).await,
        "embedded"
    );
    assert_eq!(
        serve_frontend(embedded, request("/assets/missing.js"))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}
