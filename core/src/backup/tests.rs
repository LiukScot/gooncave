use super::*;
#[tokio::test]
async fn an_import_waits_for_a_running_sync_cycle() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let file = db.call(|c| sync::backup_file(c)).await.unwrap();
    let mut body =
        b"--x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b.json.gz\"\r\n\r\n"
            .to_vec();
    body.extend(file);
    body.extend(b"\r\n--x--\r\n");
    let import = || {
        routes().with_state(db.clone()).oneshot(
            Request::post("/backup")
                .header("content-type", "multipart/form-data; boundary=x")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
    };

    // A cycle between its read of the folder and its save would overwrite what the import wrote.
    let cycle = db.sync.running.lock().await;
    let during = tokio::time::timeout(std::time::Duration::from_millis(200), import()).await;
    assert!(during.is_err(), "the import ran during a sync cycle");
    drop(cycle);
    assert_eq!(import().await.unwrap().status(), 200);
}
