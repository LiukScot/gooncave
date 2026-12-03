use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, SystemTime},
};

use gooncave_core::{
    db::Database,
    http::{Frontend, Server},
    library,
};
use reqwest::{multipart, Client, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::{sync::oneshot, task::JoinHandle};

mod boundaries;
mod gallery;
mod reads;
mod uploads;

struct Running {
    origin: String,
    client: Client,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Running {
    async fn start(database: Database) -> Self {
        let server = Server::bind(database, 0, Frontend::Embedded(Arc::new(|_| None)))
            .await
            .unwrap();
        let origin = server.origin.clone();
        let (shutdown, receiver) = oneshot::channel();
        Self {
            origin,
            client: Client::new(),
            shutdown,
            task: tokio::spawn(server.serve(receiver)),
        }
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(format!("{}{path}", self.origin))
            .send()
            .await
            .unwrap();
        (
            response.status(),
            response.json().await.unwrap_or(Value::Null),
        )
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .client
            .request(method, format!("{}{path}", self.origin))
            .json(&body)
            .send()
            .await
            .unwrap();
        (
            response.status(),
            response.json().await.unwrap_or(Value::Null),
        )
    }

    async fn files(&self, query: &str) -> Vec<Value> {
        let (status, body) = self.get(&format!("/files{query}")).await;
        assert_eq!(status, 200, "{body}");
        body["files"].as_array().unwrap().clone()
    }

    /// The startup scan runs in the background; waits until it has scanned every folder.
    async fn idle_folders(&self) -> Vec<Value> {
        for _ in 0..200 {
            let folders = self.get("/folders").await.1["folders"]
                .as_array()
                .unwrap()
                .clone();
            if folders
                .iter()
                .all(|folder| folder["lastScanAt"].is_string())
                && self.get("/library/progress").await.1["scanning"] == false
            {
                return folders;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the background scan did not finish");
    }

    async fn stop(self) {
        self.shutdown.send(()).unwrap();
        self.task.await.unwrap().unwrap();
    }
}

fn ffmpeg(arguments: &[&str], output: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(arguments)
        .arg(output)
        .status()
        .expect("FFmpeg must be installed to run the library tests");
    assert!(status.success(), "ffmpeg failed for {}", output.display());
}

fn picture(path: &Path, source: &str) {
    ffmpeg(&["-f", "lavfi", "-i", source, "-frames:v", "1"], path);
}

#[tokio::test]
async fn baseline_jpeg_gets_a_nonempty_thumbnail() {
    let directory = TempDir::new().unwrap();
    let source = directory.path().join("baseline.jpg");
    std::fs::write(&source, include_bytes!("../fixtures/baseline.jpg")).unwrap();
    let probe = gooncave_core::media::probe(&source, gooncave_core::media::MediaKind::Image)
        .await
        .unwrap();
    let thumbnail = gooncave_core::media::thumbnail(
        &source,
        gooncave_core::media::MediaKind::Image,
        probe,
        directory.path(),
        "baseline",
        true,
    )
    .await
    .unwrap();
    let bytes = std::fs::read(thumbnail).unwrap();
    assert!(bytes.starts_with(&[0xff, 0xd8]), "thumbnail must be a JPEG");
    assert!(bytes.ends_with(&[0xff, 0xd9]), "thumbnail must be complete");
}

fn set_mtime(path: &Path, seconds: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

/// A JPEG whose EXIF says "rotate 90° clockwise", so its displayed shape differs from its pixels.
fn rotated_jpeg(path: &Path) {
    let plain = path.with_extension("plain.jpg");
    picture(&plain, "color=c=red:size=200x100");
    let bytes = std::fs::read(&plain).unwrap();
    std::fs::remove_file(&plain).unwrap();
    let mut payload = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
    payload.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
    let mut out = bytes[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&bytes[2..]);
    std::fs::write(path, out).unwrap();
}

struct Library {
    _directory: TempDir,
    data: PathBuf,
    root: PathBuf,
}

/// Four media files with distinct shapes and modification times, plus files a scan must ignore.
fn library() -> Library {
    let directory = TempDir::new().unwrap();
    let data = directory.path().join("data");
    let root = directory.path().join("library");
    std::fs::create_dir_all(root.join("Comics")).unwrap();
    rotated_jpeg(&root.join("photo.jpg"));
    set_mtime(&root.join("photo.jpg"), 3_000);
    picture(&root.join("Comics/strip.png"), "color=c=blue:size=100x1200");
    set_mtime(&root.join("Comics/strip.png"), 1_000);
    ffmpeg(
        &["-f", "lavfi", "-i", "testsrc=size=120x80:rate=5", "-t", "1"],
        &root.join("loop.gif"),
    );
    set_mtime(&root.join("loop.gif"), 4_000);
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=10",
            "-t",
            "2",
            "-c:v",
            "mpeg4",
        ],
        &root.join("clip.mp4"),
    );
    set_mtime(&root.join("clip.mp4"), 2_000);
    std::fs::write(root.join("notes.txt"), "not media").unwrap();
    std::fs::write(directory.path().join("outside.png"), "private").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(directory.path().join("outside.png"), root.join("link.png"))
        .unwrap();
    Library {
        _directory: directory,
        data,
        root,
    }
}

fn name(file: &Value) -> String {
    Path::new(file["path"].as_str().unwrap())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}
