use super::*;
use crate::{
    remote_folder::Folder,
    sync::{
        run,
        tests::{fixtures, Device},
        Trigger,
    },
};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Uri},
    response::IntoResponse,
};
use std::sync::Arc;

const SNAPSHOT: &str = "GoonCave/library.json.gz";

#[derive(Clone)]
struct File {
    id: String,
    metadata: Value,
    body: Vec<u8>,
    trashed: bool,
}

/// A local Google Drive that behaves as its API documents, and how it misbehaves.
#[derive(Default)]
struct Store {
    files: Vec<File>,
    made: usize,
    /// Tokens handed out.
    tokens: usize,
    /// Tokens up to this one are no longer accepted.
    ended: usize,
    revoked: bool,
    full: bool,
    /// How many requests it still answers with a rate limit.
    busy: usize,
    /// The next listing of the sync file finds this version, put there by another device, only
    /// after the answer was sent.
    late: Option<Vec<u8>>,
    pending: Option<Value>,
    uploads: usize,
    searches: usize,
    page: Option<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Google(Arc<Mutex<Store>>, String);

impl Store {
    fn add(&mut self, metadata: Value, body: Vec<u8>) -> String {
        self.made += 1;
        let id = format!("id-{:03}", self.made);
        self.files.push(File {
            id: id.clone(),
            metadata,
            body,
            trashed: false,
        });
        id
    }

    fn dead(&self, id: &str) -> bool {
        match self.files.iter().find(|file| file.id == id) {
            None => true,
            Some(file) => {
                file.trashed
                    || file.metadata["parents"][0]
                        .as_str()
                        .is_some_and(|parent| self.dead(parent))
            }
        }
    }

    /// Answers the searches this client sends, and no others.
    fn search(&self, search: &str) -> Vec<&File> {
        let conditions: Vec<&str> = search.split(" and ").collect();
        self.files
            .iter()
            .filter(|file| {
                let folder = file.metadata["mimeType"] == FOLDER_TYPE;
                conditions.iter().all(|condition| {
                    let value = condition.split('\'').nth(1).unwrap_or_default();
                    match *condition {
                        "trashed = false" => !self.dead(&file.id),
                        "'me' in owners" => true,
                        c if c.starts_with("name = ") => file.metadata["name"] == value,
                        c if c.starts_with("mimeType = ") => folder,
                        c if c.starts_with("mimeType != ") => !folder,
                        c if c.ends_with(" in parents") => file.metadata["parents"][0] == value,
                        c if c.starts_with("properties has") => {
                            file.metadata["properties"][MARK.0] == MARK.1
                        }
                        c if c.starts_with("value=") => true,
                        c => panic!("Drive does not know the condition {c}"),
                    }
                })
            })
            .collect()
    }
}

impl Google {
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.0.lock().unwrap()
    }

    /// The ids of the files with this name.
    fn named(&self, name: &str) -> Vec<String> {
        self.store()
            .files
            .iter()
            .filter(|file| file.metadata["name"] == name)
            .map(|file| file.id.clone())
            .collect()
    }

    fn access(&self) -> Access {
        let mut store = self.store();
        store.tokens += 1;
        google::test_access(&format!("token-{}", store.tokens), 3600)
    }

    async fn drive(&self) -> Drive {
        Drive::connect(google::Granted {
            access: self.access(),
            refresh_token: "refresh".into(),
        })
        .await
        .unwrap()
    }

    /// Withdraws GoonCave's access, as from the Google account's settings.
    pub(crate) fn revoke(&self) {
        self.store().revoked = true;
    }

    /// Points a device at this Drive instead of a WebDAV folder.
    pub(crate) async fn join(&self, device: &Device) {
        let login = self.drive().await.login;
        device
            .sql(&format!(
                "DELETE FROM user_settings WHERE key = 'sync.webdav';
                 INSERT INTO user_settings (user_id, key, value) VALUES
                 ('{}', 'sync.googleDrive', '{}')",
                crate::db::OWNER_ID,
                json!({"refreshToken": login.refresh_token, "folder": login.root, "account": login.account})
            ))
            .await;
    }
}

fn error(status: StatusCode, reason: &str) -> axum::response::Response {
    (
        status,
        axum::Json(json!({"error": {"errors": [{"reason": reason}]}})),
    )
        .into_response()
}

async fn answer(
    State(google): State<Google>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> axum::response::Response {
    let address = reqwest::Url::parse(&format!("http://local{uri}")).unwrap();
    let query: HashMap<String, String> = address.query_pairs().into_owned().collect();
    let mut store = google.0.lock().unwrap();
    let path = uri.path();
    if path == "/token" {
        if store.revoked {
            let refusal = json!({"error": "invalid_grant"});
            return (StatusCode::BAD_REQUEST, axum::Json(refusal)).into_response();
        }
        store.tokens += 1;
        let form =
            reqwest::Url::parse(&format!("http://local/?{}", String::from_utf8_lossy(&body)))
                .unwrap();
        let mut token = json!({"access_token": format!("token-{}", store.tokens), "expires_in": 3600, "scope": "https://www.googleapis.com/auth/drive.file"});
        if form.query_pairs().any(|(key, _)| key == "code") {
            token["refresh_token"] = json!("refresh");
        }
        return axum::Json(token).into_response();
    }
    if path == "/session" {
        let metadata = store.pending.take().unwrap();
        store.uploads += 1;
        let id = store.add(metadata, body.to_vec());
        return axum::Json(json!({"id": id})).into_response();
    }
    let token = headers.get("authorization").and_then(|value| {
        value
            .to_str()
            .ok()?
            .strip_prefix("Bearer token-")?
            .parse()
            .ok()
    });
    if token.is_none_or(|token: usize| token <= store.ended) {
        return error(StatusCode::UNAUTHORIZED, "authError");
    }
    if store.busy > 0 {
        store.busy -= 1;
        return error(StatusCode::FORBIDDEN, "userRateLimitExceeded");
    }
    match (method.as_str(), path) {
        ("GET", "/about") => {
            axum::Json(json!({"user": {"emailAddress": "ann@example.com"}})).into_response()
        }
        ("GET", "/files") => {
            store.searches += 1;
            let found: Vec<Value> = store
                .search(&query["q"])
                .iter()
                .map(|file| json!({"id": file.id, "name": file.metadata["name"], "createdTime": format!("2026-01-01T00:00:00.{}Z", &file.id[3..])}))
                .collect();
            let size = store.page.unwrap_or(1000);
            let start: usize = query.get("pageToken").map_or(0, |at| at.parse().unwrap());
            let end = (start + size).min(found.len());
            let mut page = json!({"files": found[start..end]});
            if end < found.len() {
                page["nextPageToken"] = json!(end.to_string());
            }
            if query["q"].contains("library.json.gz") {
                if let Some(body) = store.late.take() {
                    let old = store.search(&query["q"])[0].clone();
                    store.files.retain(|file| file.id != old.id);
                    store.add(old.metadata, body);
                }
            }
            axum::Json(page).into_response()
        }
        ("POST", "/files") => {
            let id = store.add(serde_json::from_slice(&body).unwrap(), Vec::new());
            axum::Json(json!({"id": id})).into_response()
        }
        ("POST", "/upload/files") if store.full => {
            error(StatusCode::FORBIDDEN, "storageQuotaExceeded")
        }
        ("POST", "/upload/files") => {
            store.pending = Some(serde_json::from_slice(&body).unwrap());
            [("location", format!("{}/session", google.1))].into_response()
        }
        (method, path) => {
            let id = path.strip_prefix("/files/").unwrap();
            let Some(file) = store.files.iter().find(|file| file.id == id).cloned() else {
                return error(StatusCode::NOT_FOUND, "notFound");
            };
            match method {
                "DELETE" => {
                    store.files.retain(|file| file.id != id);
                    StatusCode::NO_CONTENT.into_response()
                }
                _ if query.get("alt").is_some_and(|alt| alt == "media") => {
                    file.body.into_response()
                }
                _ => axum::Json(json!({"trashed": store.dead(id)})).into_response(),
            }
        }
    }
}

pub(crate) async fn serve() -> Google {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    google::use_fake(&base);
    let google = Google(Arc::default(), base);
    let app = axum::Router::new()
        .fallback(answer)
        .with_state(google.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    google
}

async fn message<T>(result: impl std::future::Future<Output = Result<T>>) -> String {
    match result.await {
        Ok(_) => panic!("this must fail"),
        Err(error) => error.to_string(),
    }
}

async fn put(drive: &Drive, body: &[u8], condition: Condition<'_>) -> String {
    match drive.put(SNAPSHOT, body.to_vec(), condition).await.unwrap() {
        Put::Written(Some(version)) => version,
        _ => panic!("Drive always writes"),
    }
}

async fn score(device: &Device) -> Option<String> {
    device
        .value("SELECT CAST(score AS TEXT) FROM file_votes")
        .await
}

fn vote(score: i64, name: &str) -> String {
    format!(
        "INSERT INTO file_votes (file_id, score, last_vote_at)
           SELECT id, {score}, strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM files WHERE path LIKE '%{name}'"
    )
}

#[tokio::test]
async fn a_second_device_finds_the_folder_even_when_it_was_renamed() {
    let google = serve().await;
    let first = google.drive().await.login;
    google.store().files[0].metadata["name"] = json!("Pictures");
    let second = google.drive().await.login;
    assert_eq!(first.root, second.root);
    assert_eq!(second.account, "ann@example.com");
    // One in the trash is not used again.
    google.store().files[0].trashed = true;
    assert_ne!(google.drive().await.login.root, first.root);
}

#[tokio::test]
async fn two_uploads_at_once_keep_both_versions_until_one_holds_them_together() {
    let google = serve().await;
    let (a, b) = (google.drive().await, google.drive().await);
    let first = put(&a, b"first", Condition::Absent).await;
    put(&a, b"from a", Condition::Matches(&first)).await;
    let from_b = put(&b, b"from b", Condition::Matches(&first)).await;

    let Fetched::Found(mut bodies, Some(both)) = b.get(SNAPSHOT, Some(&from_b)).await.unwrap()
    else {
        panic!("another version is there")
    };
    bodies.sort();
    assert_eq!(bodies, [b"from a".to_vec(), b"from b".to_vec()]);

    let merged = put(&b, b"both", Condition::Matches(&both)).await;
    assert_eq!(
        google.named("library.json.gz"),
        std::slice::from_ref(&merged)
    );
    assert!(matches!(
        b.get(SNAPSHOT, Some(&merged)).await.unwrap(),
        Fetched::Unchanged
    ));
}

#[tokio::test]
async fn devices_that_upload_together_end_with_each_others_changes() {
    let google = serve().await;
    let files = fixtures();
    let pictures = [("a.png", &*files.first), ("b.png", &*files.second)];
    let (a, b) = (
        Device::open("http://localhost", &pictures).await,
        Device::open("http://localhost", &pictures).await,
    );
    google.join(&a).await;
    google.join(&b).await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;

    // A second version beside the first is what two uploads at once leave.
    a.sql(&vote(1, "a.png")).await;
    b.sql(&vote(-1, "b.png")).await;
    let before = google.store().files.clone();
    a.sync(Trigger::Full).await;
    let from_a = google.store().files.clone();
    google.store().files = before;
    b.sync(Trigger::Full).await;
    let mine = google.named("library.json.gz");
    google
        .store()
        .files
        .extend(from_a.into_iter().filter_map(|mut file| {
            (file.metadata["name"] == "library.json.gz").then(|| {
                file.id = "id-900".into();
                file
            })
        }));
    assert_eq!((mine.len(), google.named("library.json.gz").len()), (1, 2));

    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;
    for device in [&a, &b] {
        assert_eq!(
            device
                .value(
                    "SELECT group_concat(score) FROM (SELECT score FROM file_votes ORDER BY score)"
                )
                .await
                .as_deref(),
            Some("-1,1")
        );
    }
    assert_eq!(google.named("library.json.gz").len(), 1);
}

#[tokio::test]
async fn a_file_replaced_during_the_read_is_read_again() {
    let google = serve().await;
    let drive = google.drive().await;
    put(&drive, b"old", Condition::Absent).await;
    google.store().late = Some(b"new".to_vec());
    let Fetched::Found(bodies, _) = drive.get(SNAPSHOT, None).await.unwrap() else {
        panic!("the new version is there")
    };
    assert_eq!(bodies, [b"new".to_vec()]);
}

#[tokio::test]
async fn an_ended_access_is_renewed_and_a_withdrawn_one_asks_to_connect_again() {
    let google = serve().await;
    let drive = google.drive().await;
    let end = || {
        let mut store = google.store();
        store.ended = store.tokens;
    };
    // Google stops accepting the token before its time.
    end();
    assert!(matches!(
        drive.get(SNAPSHOT, None).await.unwrap(),
        Fetched::Missing
    ));

    // One about to end is not used.
    let login = drive.login.clone();
    let ending = Drive::new(login, Some(google::test_access("token-old", 200))).unwrap();
    let tokens = google.store().tokens;
    ending.list(ROOT).await.unwrap();
    assert_eq!(google.store().tokens, tokens + 1);

    end();
    google.store().revoked = true;
    assert!(message(drive.get(SNAPSHOT, None))
        .await
        .contains("Connect Google Drive again"));
}

#[tokio::test]
async fn a_full_drive_says_so_and_keeps_the_old_file() {
    let google = serve().await;
    let drive = google.drive().await;
    let first = put(&drive, b"first", Condition::Absent).await;
    google.store().full = true;
    let write = drive.put(SNAPSHOT, b"next".to_vec(), Condition::Matches(&first));
    assert!(message(write).await.contains("Google Drive is full"));
    assert_eq!(google.named("library.json.gz"), [first]);
}

#[tokio::test]
async fn a_busy_drive_is_asked_again_after_a_pause() {
    let google = serve().await;
    let drive = google.drive().await;
    google.store().busy = 1;
    let started = std::time::Instant::now();
    drive.list(ROOT).await.unwrap();
    assert!(started.elapsed() >= WAITS[0]);
    assert_eq!(
        refused(StatusCode::TOO_MANY_REQUESTS, "rateLimitExceeded").to_string(),
        "Google Drive is busy. GoonCave tries again by itself."
    );
}

#[tokio::test]
async fn a_deleted_folder_stops_the_sync_instead_of_looking_empty() {
    let google = serve().await;
    let drive = google.drive().await;
    drive.create_folder("GoonCave/media/").await.unwrap();
    google.store().files[0].trashed = true;
    for failed in [
        message(drive.get(SNAPSHOT, None)).await,
        message(drive.list("GoonCave/media/")).await,
        message(drive.create_folder("GoonCave/backups/")).await,
    ] {
        assert!(failed.contains("was deleted from Google Drive"), "{failed}");
    }
}

#[tokio::test]
async fn a_deleted_subfolder_is_made_again() {
    let google = serve().await;
    let drive = google.drive().await;
    let picture = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(picture.path(), b"picture").unwrap();
    let path = "GoonCave/media/a.png";
    drive.create_folder("GoonCave/media/").await.unwrap();
    drive.put_file(path, picture.path()).await.unwrap();
    let folder = google.named("media")[0].clone();
    google
        .store()
        .files
        .retain(|file| file.id != folder && file.metadata["name"] != "a.png");

    assert!(drive.list("GoonCave/media/").await.unwrap().is_empty());
    drive.create_folder("GoonCave/media/").await.unwrap();
    drive.put_file(path, picture.path()).await.unwrap();
    assert_eq!(drive.list("GoonCave/media/").await.unwrap(), ["a.png"]);
}

#[tokio::test]
async fn originals_go_up_and_come_back_without_a_search_for_each() {
    let google = serve().await;
    google.store().page = Some(1);
    let drive = google.drive().await;
    let source = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(source.path(), b"picture").unwrap();
    drive.create_folder("GoonCave/media/").await.unwrap();
    for name in ["a.png", "b.png", "c'd.png"] {
        let path = format!("GoonCave/media/{name}");
        drive.put_file(&path, source.path()).await.unwrap();
    }
    let other = google.drive().await;
    let mut names = other.list("GoonCave/media/").await.unwrap();
    names.sort();
    assert_eq!(names, ["a.png", "b.png", "c'd.png"]);

    let searches = google.store().searches;
    let target = tempfile::NamedTempFile::new().unwrap();
    let got = other
        .download("GoonCave/media/b.png", target.path(), 7)
        .await
        .unwrap();
    assert_eq!(got, crate::library::sha256_of(source.path()).ok());
    let (url, headers) = other
        .download_request("GoonCave/media/b.png")
        .await
        .unwrap();
    assert!(url.ends_with(&format!("/files/{}?alt=media", google.named("b.png")[0])));
    assert_eq!(
        headers[0].1,
        format!("Bearer token-{}", google.store().tokens)
    );
    assert_eq!(google.store().searches, searches);

    assert!(
        message(other.download("GoonCave/media/b.png", target.path(), 6))
            .await
            .contains("larger than expected")
    );
    other.delete("GoonCave/media/b.png").await.unwrap();
    assert!(google.named("b.png").is_empty());
    let missing = other.download("GoonCave/media/b.png", target.path(), 7);
    assert_eq!(missing.await.unwrap(), None);
}

#[tokio::test]
async fn copies_uploaded_by_two_devices_are_deleted_together() {
    let google = serve().await;
    let (a, b) = (google.drive().await, google.drive().await);
    let source = tempfile::NamedTempFile::new().unwrap();
    for drive in [&a, &b] {
        drive.create_folder("GoonCave/media/").await.unwrap();
        drive
            .put_file("GoonCave/media/a.png", source.path())
            .await
            .unwrap();
    }
    assert_eq!(google.named("a.png").len(), 2);
    a.delete("GoonCave/media/a.png").await.unwrap();
    assert!(google.named("a.png").is_empty());
}

#[tokio::test]
async fn connecting_drive_replaces_webdav_only_once_the_person_signed_in() {
    let google = serve().await;
    let files = fixtures();
    let (url, dav) = crate::sync::tests::serve().await;
    let device = Device::open(&url, &[("a.png", &files.first)]).await;
    device.sql(&vote(1, "a.png")).await;
    device.sync(Trigger::Full).await;
    let request = |method: &'static str, path: &'static str| {
        let app = crate::sync::routes().with_state(device.db.clone());
        async move {
            use tower::ServiceExt;
            let request = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            assert_eq!(response.status(), 200);
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&body).unwrap()
        }
    };
    // Answers a sign-in page as Google does, with `extra` beside the state.
    let visit = |open: &Value, extra: &str| {
        let page = reqwest::Url::parse(open.as_str().unwrap()).unwrap();
        let field = |name: &str| {
            let found = page.query_pairs().find(|(key, _)| key == name);
            found.unwrap().1.into_owned()
        };
        assert_eq!(field("scope"), "https://www.googleapis.com/auth/drive.file");
        assert_eq!(field("code_challenge_method"), "S256");
        format!(
            "{}/?state={}&{extra}",
            field("redirect_uri"),
            field("state")
        )
    };
    let settled = || async {
        // Ends as soon as the sign-in does.
        for _ in 0..200 {
            let state = request("GET", "/sync/google").await;
            if state["waiting"] == false {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the sign-in never ended")
    };

    // Cancelled: the address stops answering and WebDAV stays.
    let open = request("POST", "/sync/google").await["open"].clone();
    assert_eq!(request("GET", "/sync/google").await["waiting"], true);
    request("DELETE", "/sync/google").await;
    tokio::task::yield_now().await;
    assert!(reqwest::get(visit(&open, "code=x")).await.is_err());
    // Refused by the person: the reason shows and WebDAV stays.
    let open = request("POST", "/sync/google").await["open"].clone();
    let forged = visit(&open, "code=x").replace("state=", "state=0");
    assert_eq!(reqwest::get(forged).await.unwrap().status(), 404);
    let page = reqwest::get(visit(&open, "error=access_denied")).await;
    assert!(page
        .unwrap()
        .text()
        .await
        .unwrap()
        .contains("did not get access"));
    assert!(settled().await["error"]
        .as_str()
        .unwrap()
        .contains("did not get access"));
    assert_eq!(request("GET", "/sync/settings").await["url"], json!(url));

    let open = request("POST", "/sync/google").await["open"].clone();
    reqwest::get(visit(&open, "code=x")).await.unwrap();
    assert_eq!(settled().await, json!({"waiting": false, "error": null}));
    let settings = request("GET", "/sync/settings").await;
    assert_eq!(settings["url"], Value::Null);
    assert_eq!(settings["googleAccount"], "ann@example.com");
    assert!(!settings.to_string().contains("refresh"));

    // The library goes to Drive, and nothing more to WebDAV.
    let before = dav.files();
    // As after its picture went to the new folder.
    device.sees_folder_of(&device).await;
    device.sync(Trigger::Full).await;
    assert_eq!(google.named("library.json.gz").len(), 1);
    assert!(dav.files() == before);
    let other = Device::open(&url, &[("a.png", &files.first)]).await;
    google.join(&other).await;
    other.sync(Trigger::Full).await;
    assert_eq!(score(&other).await.as_deref(), Some("1"));
    // The sign-in never leaves the device.
    let body = google
        .store()
        .files
        .iter()
        .find(|file| !file.body.is_empty())
        .unwrap()
        .body
        .clone();
    let mut text = String::new();
    use std::io::Read;
    flate2::read::GzDecoder::new(&body[..])
        .read_to_string(&mut text)
        .unwrap();
    assert!(!text.contains("googleDrive") && !text.contains("ann@example.com"));

    request("DELETE", "/sync/settings").await;
    let settings = request("GET", "/sync/settings").await;
    assert_eq!(settings["googleAccount"], Value::Null);
    assert!(crate::sync::connected_folder(&device.db)
        .await
        .unwrap()
        .is_none());
    assert!(run(&device.db, Trigger::Full).await.is_ok());
}

#[tokio::test]
async fn connecting_webdav_replaces_drive_once_its_folder_answered() {
    let google = serve().await;
    let (url, _dav) = crate::sync::tests::serve().await;
    let device = Device::open(&url, &[]).await;
    google.join(&device).await;
    let connect = |url: String| {
        let app = crate::sync::routes().with_state(device.db.clone());
        async move {
            use tower::ServiceExt;
            let body = json!({"url": url, "username": "ann", "password": "fake"});
            let request = axum::http::Request::builder()
                .method("PUT")
                .uri("/sync/settings")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            app.oneshot(request).await.unwrap().status()
        }
    };
    let on_drive = || async {
        matches!(
            crate::sync::connected_folder(&device.db).await.unwrap(),
            Some(Folder::Drive(_))
        )
    };
    // Nothing listens there.
    assert!(!connect("http://127.0.0.1:1".into()).await.is_success());
    assert!(on_drive().await);
    assert_eq!(connect(url).await, 200);
    assert!(!on_drive().await);
    assert_eq!(
        device
            .value("SELECT group_concat(key) FROM user_settings WHERE key IN ('sync.webdav', 'sync.googleDrive')")
            .await
            .as_deref(),
        Some("sync.webdav")
    );
}

#[tokio::test]
async fn a_connected_drive_keeps_its_access_between_uses() {
    let google = serve().await;
    let device = Device::open("http://localhost", &[]).await;
    google.join(&device).await;
    let open = || async {
        match crate::sync::connected_folder(&device.db).await.unwrap() {
            Some(Folder::Drive(drive)) => drive,
            _ => panic!("Drive is connected"),
        }
    };
    assert!(Arc::ptr_eq(&open().await, &open().await));
}

#[test]
fn an_access_counts_as_ended_five_minutes_early() {
    assert!(google::test_access("a", 301).fresh());
    assert!(!google::test_access("a", 299).fresh());
}

#[test]
fn a_large_sync_file_gets_more_time_to_upload() {
    // 30 MB at 1.5 Mbps take 160 seconds.
    assert!(super::upload_limit(30 << 20) > Duration::from_secs(160));
    assert!(super::upload_limit(0) >= Duration::from_secs(60));
}
