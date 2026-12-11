//! Alone in its file: a registered decoder replaces FFmpeg for the whole process.

use gooncave_core::{
    db::Database,
    decoder::{self, Decoder},
    http::{Frontend, Server},
    media::{MediaKind, Probe},
};
use serde_json::Value;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// Opens pictures and no video, as the iPhone does with a WebM.
struct Pictures;

impl Decoder for Pictures {
    fn probe(&self, _: &Path, kind: MediaKind) -> Result<Probe, String> {
        match kind {
            MediaKind::Image => Ok(Probe {
                width: Some(40),
                height: Some(30),
                duration_ms: None,
                audio: false,
            }),
            MediaKind::Video => Err("Cannot Open".into()),
        }
    }

    fn frame(
        &self,
        _: &Path,
        kind: MediaKind,
        _: Option<f64>,
        _: u32,
    ) -> Result<image::RgbImage, String> {
        match kind {
            MediaKind::Image => Ok(image::RgbImage::new(40, 30)),
            MediaKind::Video => Err("Cannot Open".into()),
        }
    }
}

#[tokio::test]
async fn videos_the_platform_cannot_open_are_marked_and_do_not_wait_for_tags() {
    decoder::register(Box::new(Pictures));
    let dir = tempfile::tempdir().unwrap();
    let (data, library) = (dir.path().join("data"), dir.path().join("library"));
    let db = Database::open(&data, &library).unwrap();
    for name in ["picture.png", "clip.WEBM", "clip.mp4"] {
        std::fs::write(library.join(name), name).unwrap();
    }
    let server = Server::bind(db, 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    let origin = server.origin.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let serving = tokio::spawn(server.serve(stopped));
    let get = |path: &'static str| {
        let url = format!("{origin}{path}");
        async move {
            let response = reqwest::get(url).await.unwrap();
            response.json::<Value>().await.unwrap()
        }
    };

    let deadline = Instant::now() + Duration::from_secs(20);
    let files = loop {
        let files = get("/files").await["files"].as_array().unwrap().clone();
        if files.len() == 3 || Instant::now() > deadline {
            break files;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(files.len(), 3, "{files:?}");
    for file in &files {
        let path = file["path"].as_str().unwrap();
        assert_eq!(file["unreadable"], path.ends_with(".WEBM"), "{file}");
    }
    // The MP4 still counts: one that does not open is a damaged file, which the owner must see.
    assert_eq!(get("/tagging").await["total"], 2);

    let _ = stop.send(());
    serving.await.unwrap().unwrap();
}
