use super::*;
use crate::library::NOW;
use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use std::{path::Path, process::Command, sync::Arc};

#[test]
fn the_saved_password_only_goes_to_the_server_it_was_saved_for() {
    let saved = Webdav {
        url: "https://dav.example/remote.php/dav".into(),
        username: "someone".into(),
        password: "fake-password".into(),
    };
    let kept = |url| saved_password(Some(&saved), url);
    assert_eq!(kept("https://dav.example/other/folder"), "fake-password");
    assert_eq!(kept("https://evil.example/remote.php/dav"), "");
    assert_eq!(kept("http://dav.example/remote.php/dav"), "");
    assert_eq!(kept("https://dav.example:8443/remote.php/dav"), "");
    assert_eq!(saved_password(None, "https://dav.example/"), "");
}

/// Path → (body, version used as the ETag).
type Files = HashMap<String, (Vec<u8>, u64)>;

/// An in-memory WebDAV folder with ETags; a path ending in `/` marks a folder.
#[derive(Clone, Default)]
pub(crate) struct Dav(pub(crate) Arc<Mutex<Files>>, Arc<Mutex<Quirks>>);

/// How the folder misbehaves.
#[derive(Default)]
struct Quirks {
    /// The next PUT stops halfway. Like Nextcloud, a PUT over an existing file leaves half
    /// of it there, and a PUT to a new path leaves nothing.
    cut_next_put: bool,
    /// Another device writes the sync file right after the next PUT.
    write_after_next_put: bool,
    /// MOVE is not supported.
    no_move: bool,
    /// MOVE refuses every `If` header, as a server that only knows lock tokens does.
    refuse_if: bool,
    /// HEAD gives no ETag.
    no_head_etag: bool,
    /// Files whose path contains this cannot be read, written or deleted.
    refused: Option<String>,
    /// Reads never get an answer.
    silent: bool,
    /// The files whose content was sent.
    sent: Vec<String>,
}

impl Dav {
    pub(crate) fn files(&self) -> HashMap<String, (Vec<u8>, u64)> {
        self.0.lock().unwrap().clone()
    }

    /// The names in `GoonCave/` that start with `start`.
    fn named(&self, start: &str) -> Vec<String> {
        self.files()
            .into_keys()
            .filter_map(|path| Some(path.strip_prefix("/dav/GoonCave/")?.to_owned()))
            .filter(|name| name.starts_with(start))
            .collect()
    }

    /// The files read since the last call.
    fn take_sent(&self) -> Vec<String> {
        std::mem::take(&mut self.1.lock().unwrap().sent)
    }

    pub(crate) fn refuse(&self, part: &str) {
        self.1.lock().unwrap().refused = Some(part.into());
    }
}

async fn dav(
    State(dav): State<Dav>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_owned();
    if method == Method::GET && dav.1.lock().unwrap().silent {
        std::future::pending::<()>().await;
    }
    let mut files = dav.0.lock().unwrap();
    let mut quirks = dav.1.lock().unwrap();
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    match method.as_str() {
        "GET" | "PUT" | "DELETE"
            if quirks
                .refused
                .as_ref()
                .is_some_and(|part| path.contains(part)) =>
        {
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        "GET" => match files.get(&path) {
            Some((_, version)) if header("if-none-match") == Some(&format!("\"{version}\"")) => {
                StatusCode::NOT_MODIFIED.into_response()
            }
            Some((body, version)) => {
                quirks.sent.push(path.clone());
                ([("etag", format!("\"{version}\""))], body.clone()).into_response()
            }
            None => StatusCode::NOT_FOUND.into_response(),
        },
        "PUT" => {
            let current = files.get(&path).map(|(_, v)| format!("\"{v}\""));
            if (header("if-none-match") == Some("*") && current.is_some())
                || header("if-match").is_some_and(|tag| current.as_deref() != Some(tag))
            {
                return StatusCode::PRECONDITION_FAILED.into_response();
            }
            let version = files.values().map(|(_, v)| *v).max().unwrap_or(0) + 1;
            if std::mem::take(&mut quirks.cut_next_put) {
                if current.is_some() {
                    files.insert(path, (body[..body.len() / 2].to_vec(), version));
                }
                return StatusCode::BAD_REQUEST.into_response();
            }
            files.insert(path, (body.to_vec(), version));
            if std::mem::take(&mut quirks.write_after_next_put) {
                files.insert(
                    "/dav/GoonCave/library.json.gz".into(),
                    (b"another device".to_vec(), version + 1),
                );
            }
            (StatusCode::CREATED, [("etag", format!("\"{version}\""))]).into_response()
        }
        "HEAD" if quirks.no_head_etag && files.contains_key(&path) => {
            StatusCode::OK.into_response()
        }
        "HEAD" => match files.get(&path) {
            Some((_, version)) => [("etag", format!("\"{version}\""))].into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        "MOVE" if quirks.no_move => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        "MOVE" => {
            let target = header("destination").unwrap().to_owned();
            let target_path = reqwest::Url::parse(&target).unwrap().path().to_owned();
            let current = files.get(&target_path).map(|(_, v)| *v);
            let expected = current.map(|v| format!("<{target}> ([\"{v}\"])"));
            if (header("overwrite") == Some("F") && current.is_some())
                || header("if")
                    .is_some_and(|tag| quirks.refuse_if || expected.as_deref() != Some(tag))
            {
                return StatusCode::PRECONDITION_FAILED.into_response();
            }
            match files.remove(&path) {
                Some(file) => {
                    files.insert(target_path, file);
                    StatusCode::CREATED.into_response()
                }
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        "MKCOL" if files.contains_key(&path) => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        "MKCOL" => {
            files.insert(path, (Vec::new(), 0));
            StatusCode::CREATED.into_response()
        }
        "PROPFIND" if !files.keys().any(|p| p.starts_with(&path)) => {
            StatusCode::NOT_FOUND.into_response()
        }
        "PROPFIND" => {
            let entries: String = files
                .keys()
                .filter(|p| {
                    p.strip_prefix(&path).is_some_and(|rest| {
                        !rest.is_empty() && !rest.trim_end_matches('/').contains('/')
                    })
                })
                .chain(std::iter::once(&path))
                .map(|p| format!("<d:response><d:href>{p}</d:href></d:response>"))
                .collect();
            (
                    StatusCode::MULTI_STATUS,
                    format!(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">{entries}</d:multistatus>"#),
                )
                    .into_response()
        }
        "DELETE" => {
            files.remove(&path);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

pub(crate) async fn serve() -> (String, Dav) {
    let store = Dav::default();
    store
        .0
        .lock()
        .unwrap()
        .insert("/dav/".into(), (Vec::new(), 0));
    let app = Router::new().fallback(dav).with_state(store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}/dav"), store)
}

pub(crate) fn picture(path: &Path, source: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            source,
            "-frames:v",
            "1",
            "-y",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

pub(crate) struct Device {
    _dir: tempfile::TempDir,
    pub(crate) db: Database,
}

impl Device {
    /// A device whose pictures the folder already holds, so their records sync. A pass of the
    /// originals worker replaces this with what the folder really lists.
    pub(crate) async fn open(url: &str, pictures: &[(&str, &Path)]) -> Self {
        let device = Self::open_unshared(url, pictures).await;
        device
            .sql("INSERT OR IGNORE INTO sync_folder_originals SELECT sha256 FROM files")
            .await;
        device
    }

    /// A device whose pictures no other device can get yet.
    pub(crate) async fn open_unshared(url: &str, pictures: &[(&str, &Path)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        let root = db.library().root.clone();
        for (name, source) in pictures {
            std::fs::copy(source, root.join(name)).unwrap();
        }
        crate::library::scan(&db).await.unwrap();
        let value = json!({"url": url, "username": "owner", "password": "dav-password-1"});
        db.call(move |c| write_setting(c, CONNECTION_KEY, &value))
            .await
            .unwrap();
        Self { _dir: dir, db }
    }

    /// Lists `other`'s pictures as held by the folder, as a pass of the originals worker would
    /// after `other` uploaded them.
    pub(crate) async fn sees_folder_of(&self, other: &Device) {
        let shas: Vec<String> = other
            .db
            .call(|c| {
                let mut s = c.prepare("SELECT sha256 FROM files")?;
                let rows = s
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })
            .await
            .unwrap();
        for sha in shas {
            self.sql(&format!(
                "INSERT OR IGNORE INTO sync_folder_originals VALUES ('{sha}')"
            ))
            .await;
        }
    }

    pub(crate) async fn sql(&self, statement: &str) {
        let statement = statement.to_owned();
        self.db
            .call(move |c| Ok(c.execute_batch(&statement)?))
            .await
            .unwrap();
    }

    pub(crate) async fn value(&self, query: &str) -> Option<String> {
        let query = query.to_owned();
        self.db
            .call(move |c| {
                Ok(c.query_row(&query, [], |r| r.get::<_, Option<String>>(0))
                    .optional()?
                    .flatten())
            })
            .await
            .unwrap()
    }

    pub(crate) async fn sync(&self, trigger: Trigger) {
        run(&self.db, trigger).await.unwrap();
    }
}

use rusqlite::OptionalExtension;

pub(crate) struct Fixtures {
    _dir: tempfile::TempDir,
    pub(crate) first: std::path::PathBuf,
    pub(crate) second: std::path::PathBuf,
}

pub(crate) fn fixtures() -> Fixtures {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("first.png"), dir.path().join("second.png"));
    picture(&first, "testsrc=s=64x48");
    picture(&second, "color=c=blue:s=64x48");
    Fixtures {
        _dir: dir,
        first,
        second,
    }
}

fn vote(score: i64) -> String {
    format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, {score}, {NOW} FROM files WHERE true
                 ON CONFLICT(file_id) DO UPDATE SET score = excluded.score, last_vote_at = excluded.last_vote_at")
}

#[tokio::test]
async fn a_new_device_shows_the_gallery_in_the_order_of_the_first() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first), ("b.png", &files.second)]).await;
    let (first, second) = (
        a.value("SELECT sha256 FROM files WHERE path LIKE '%a.png'")
            .await
            .unwrap(),
        a.value("SELECT sha256 FROM files WHERE path LIKE '%b.png'")
            .await
            .unwrap(),
    );
    // The older date goes to the file whose random id would sort it first otherwise.
    a.sql(&format!("UPDATE files SET gallery_at = '2020-01-01T00:00:00.000Z' WHERE sha256 = '{first}';
                        UPDATE files SET gallery_at = '2021-01-01T00:00:00.000Z' WHERE sha256 = '{second}'")).await;
    a.sync(Trigger::Full).await;

    let b = Device::open(&url, &[]).await;
    b.sees_folder_of(&a).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value(&format!(
            "SELECT gallery_at FROM files WHERE sha256 = '{first}'"
        ))
        .await
        .as_deref(),
        Some("2020-01-01T00:00:00.000Z")
    );
    assert_eq!(
        b.value(&format!(
            "SELECT gallery_at FROM files WHERE sha256 = '{second}'"
        ))
        .await
        .as_deref(),
        Some("2021-01-01T00:00:00.000Z")
    );
}

#[tokio::test]
async fn a_file_added_again_goes_to_the_top_of_the_gallery_on_every_device() {
    let (url, _) = serve().await;
    let files = fixtures();
    let old = "2020-01-01T00:00:00.000Z";
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&format!("UPDATE files SET gallery_at = '{old}'"))
        .await;
    a.sync(Trigger::Full).await;
    let b = Device::open(&url, &[]).await;
    b.sees_folder_of(&a).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT gallery_at FROM files").await.as_deref(),
        Some(old)
    );

    crate::files::import_paths(&b.db, vec![files.first.clone()])
        .await
        .unwrap();
    let raised = b.value("SELECT gallery_at FROM files").await.unwrap();
    assert!(
        raised.as_str() > old,
        "the added file is not at its old date"
    );
    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    for device in [&a, &b] {
        assert_eq!(
            device
                .value("SELECT MIN(gallery_at) FROM files")
                .await
                .as_deref(),
            Some(raised.as_str())
        );
    }
}

#[tokio::test]
async fn two_devices_with_the_same_file_agree_on_its_oldest_gallery_date() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    let b = Device::open(&url, &[("renamed.png", &files.first)]).await;
    a.sql("UPDATE files SET gallery_at = '2021-01-01T00:00:00.000Z'")
        .await;
    b.sql("UPDATE files SET gallery_at = '2020-01-01T00:00:00.000Z'")
        .await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;
    for device in [&a, &b] {
        assert_eq!(
            device
                .value("SELECT gallery_at FROM files")
                .await
                .as_deref(),
            Some("2020-01-01T00:00:00.000Z")
        );
    }
}

#[tokio::test]
async fn a_vote_reaches_the_second_device_and_the_latest_change_wins() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&vote(1)).await;
    a.sync(Trigger::Full).await;

    let b = Device::open(&url, &[("renamed.png", &files.first)]).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("1")
    );

    b.sql(&vote(-1)).await;
    b.sync(Trigger::Change).await;
    a.sync(Trigger::Full).await;
    assert_eq!(
        a.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("-1")
    );

    // A deletion travels as a marker, so the next merge does not bring the vote back.
    a.sql("DELETE FROM file_votes").await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;
    assert_eq!(b.value("SELECT score FROM file_votes").await, None);
    assert_eq!(a.value("SELECT score FROM file_votes").await, None);
}

#[tokio::test]
async fn a_star_given_to_a_replaced_file_elsewhere_moves_to_the_better_copy() {
    let (url, _) = serve().await;
    let files = fixtures();
    let pictures = [
        ("old.png", files.first.as_path()),
        ("new.png", &files.second),
    ];
    let a = Device::open(&url, &pictures).await;
    let b = Device::open(&url, &pictures).await;
    let old = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%old.png'")
        .await
        .unwrap();
    let new = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%new.png'")
        .await
        .unwrap();
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;

    // A replaces the file while B, which has not heard of it, stars the old one.
    let (replaced, better) = (old.clone(), new.clone());
    a.db.call(move |c| {
        crate::best_quality::record(c, &replaced, &better)?;
        c.execute(
            &format!("INSERT INTO trash (sha256, trashed_at) VALUES (?1, {NOW})"),
            [&replaced],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    b.sql(&format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, 5, {NOW} FROM files WHERE sha256 = '{old}'")).await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;

    for device in [&a, &b] {
        assert_eq!(
            device
                .value(&format!(
                    "SELECT new_sha256 FROM file_replacements WHERE old_sha256 = '{old}'"
                ))
                .await,
            Some(new.clone())
        );
        assert_eq!(
            device.value(&format!("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.sha256 = '{new}'")).await.as_deref(),
            Some("5")
        );
        assert_eq!(
            device.value(&format!("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.sha256 = '{old}'")).await,
            None
        );
    }
}

#[test]
fn a_write_marks_only_the_kinds_its_table_feeds() {
    let job = Job::default();
    assert_eq!(job.take_dirty(), Dirty::all());
    assert!(job.take_dirty().is_empty());
    job.written("read_marks");
    job.written("sync_records");
    assert_eq!(job.take_dirty().kinds, HashSet::from(["read_post"]));
    job.written("active_library_folders");
    assert_eq!(job.take_dirty(), Dirty::all());
}

#[test]
fn read_marks_alone_wait_longer_to_upload() {
    let job = Job::default();
    assert_eq!(job.gap(), CHANGE_GAP);
    job.take_dirty();
    job.written("read_marks");
    assert_eq!(job.gap(), READ_MARK_GAP);
    job.written("favorite_items");
    assert_eq!(job.gap(), CHANGE_GAP);
    job.take_dirty();
    job.written("read_marks");
    // Changes stamped by a cycle that could not upload wait no longer than usual.
    job.pending_upload.store(true, Ordering::Relaxed);
    assert_eq!(job.gap(), CHANGE_GAP);
}

/// The tables `read` reads, as SQLite reports them while it prepares each statement.
fn tables_read(
    c: &mut Connection,
    read: impl FnOnce(&Connection) -> Result<()>,
) -> Result<HashSet<String>> {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let tables = Arc::new(Mutex::new(HashSet::new()));
    let seen = tables.clone();
    c.authorizer(Some(move |context: AuthContext<'_>| {
        if let AuthAction::Read { table_name, .. } = context.action {
            seen.lock().unwrap().insert(table_name.to_owned());
        }
        Authorization::Allow
    }))?;
    let result = read(c);
    c.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    result?;
    let found = std::mem::take(&mut *tables.lock().unwrap());
    Ok(found)
}

#[tokio::test]
async fn a_write_to_a_table_a_kind_reads_compares_that_kind_again() {
    let device = Device::open_unshared("http://127.0.0.1/dav", &[]).await;
    let (reads, with_triggers, without_rowid) = device
        .db
        .call(|c| {
            let names = |c: &Connection, sql: &str| -> Result<HashSet<String>> {
                let mut s = c.prepare(sql)?;
                let found = s
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(found)
            };
            let here = super::Device::load(c)?;
            let sharing = tables_read(c, |c| super::Device::load_sharing(c).map(drop))?;
            let mut reads = Vec::new();
            for &kind in KINDS {
                let mut tables = tables_read(c, |c| {
                    export_kinds(c, &here, &HashSet::from([kind]), None).map(drop)
                })?;
                assert!(!tables.is_empty(), "{kind} is not exported");
                // Records of a file are kept back until the folder may hear of it.
                if FILE_KINDS.contains(&kind) {
                    tables.extend(sharing.iter().cloned());
                }
                // Folders enter the export through this table, which the `library_folders`
                // view joins with `USING`: SQLite does not report that as a read.
                if tables.remove("library_folders") {
                    tables.insert("active_library_folders".into());
                }
                tables.remove("folders");
                // What the export is compared with, not part of it.
                tables.remove("sync_records");
                reads.push((kind, tables));
            }
            Ok((
                reads,
                names(
                    c,
                    "SELECT tbl_name FROM temp.sqlite_master
                         WHERE type = 'trigger' AND sql LIKE '%sync_file_written(%'
                         GROUP BY tbl_name HAVING count(*) = 3",
                )?,
                names(c, "SELECT name FROM pragma_table_list WHERE wr = 1")?,
            ))
        })
        .await
        .unwrap();
    for (kind, tables) in reads {
        for table in tables {
            let job = Job::default();
            job.take_dirty();
            job.written(&table);
            assert!(
                job.changed.load(Ordering::Relaxed),
                "a write to {table} does not upload {kind}"
            );
            let dirty = job.take_dirty();
            let compared = if FILE_KINDS.contains(&kind) {
                dirty.files.is_none() || with_triggers.contains(&table)
            } else {
                dirty.kinds.contains(kind)
            };
            assert!(compared, "a write to {table} does not compare {kind}");
            // SQLite's update hook never reports these, so their changes would not upload.
            assert!(!without_rowid.contains(&table), "{table} is WITHOUT ROWID");
        }
    }
    assert!(FILE_KINDS.iter().all(|kind| KINDS.contains(kind)));
}

#[test]
fn a_post_record_under_another_name_of_its_site_is_not_a_deletion() {
    let device = |sites| super::Device {
        files: HashMap::new(),
        sites: Sites(sites),
        reachable: HashSet::new(),
        known: HashSet::new(),
    };
    let here = device(vec![SiteRow {
        id: "site".into(),
        preset: Some("booru".into()),
        base: "https://booru.example.org".into(),
    }]);
    for kind in ["read_post", "pool", "favorite_choice"] {
        let id = |site| (kind.to_owned(), key(&[site, "7"]));
        let elsewhere = id("url:https://booru.example.org");
        let known = HashMap::from([(
            elsewhere.clone(),
            Stored {
                data: Some("{}".into()),
                at: now(),
                applied: 1,
            },
        )]);
        let changes = |device: &super::Device, local: Records| {
            let mut changes = Changes::default();
            diff(device, &local, &known, &mut changes).unwrap();
            (changes.saves, changes.flags)
        };

        let own = Records::from([(id("booru"), "{}".into())]);
        assert_eq!(
            changes(&here, own),
            (vec![(id("booru"), Some("{}".into()))], vec![]),
            "{kind}"
        );
        assert_eq!(
            changes(&here, Records::new()),
            (vec![(elsewhere.clone(), None)], vec![]),
            "{kind}"
        );
        // Without the site, the record waits for it instead.
        assert_eq!(
            changes(&device(vec![]), Records::new()),
            (vec![], vec![(elsewhere.clone(), false)]),
            "{kind}"
        );
    }
}

#[tokio::test]
async fn a_write_to_one_file_compares_only_that_file() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    a.sync(Trigger::Full).await;
    a.sync(Trigger::Change).await;
    let one = a
        .value("SELECT sha256 FROM files WHERE path LIKE '%one.png'")
        .await
        .unwrap();
    a.sql(&format!(
            "INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at)
             SELECT id, 'blue_sky', 'blue_sky', 'general', 'wd14', {NOW}, {NOW} FROM files WHERE sha256 = '{one}'"
        ))
        .await;
    let job = a.db.sync.clone();
    let dirty = a.db.call(move |_| Ok(job.take_dirty())).await.unwrap();
    assert!(dirty.kinds.is_empty());
    assert_eq!(dirty.files, Some(HashSet::from([one.clone()])));

    let changes =
        a.db.background_read(move |c| compare(c, &dirty))
            .await
            .unwrap();
    let saved: Vec<_> = changes.saves.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(
        saved,
        [("tag".to_owned(), key(&[&one, "blue_sky", "wd14"]))]
    );
}

#[tokio::test]
async fn a_stamp_of_one_table_neither_deletes_nor_revives_the_records_of_the_others() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&format!("{};
            INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at)
              SELECT id, 'blue_sky', 'blue_sky', 'general', 'local', {NOW}, {NOW} FROM files;", vote(1))).await;
    a.sync(Trigger::Full).await;
    let b = Device::open(&url, &[("b.png", &files.first)]).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT tag FROM file_tags WHERE tag = 'blue_sky'")
            .await
            .as_deref(),
        Some("blue_sky")
    );

    a.sql("DELETE FROM file_tags WHERE tag = 'blue_sky'").await;
    a.sync(Trigger::Change).await;
    a.sql(&format!(
            "INSERT INTO read_marks (scope, item_key, user_id, read_at)
              SELECT scope, id, '{OWNER_ID}', {NOW} FROM files, (SELECT 'file' AS scope UNION SELECT 'opened')"
        ))
        .await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;

    for device in [&a, &b] {
        assert_eq!(
            device
                .value("SELECT tag FROM file_tags WHERE tag = 'blue_sky'")
                .await,
            None
        );
        assert_eq!(
            device
                .value("SELECT CAST(score AS TEXT) FROM file_votes")
                .await
                .as_deref(),
            Some("1")
        );
    }
    assert!(b
        .value("SELECT read_at FROM read_marks WHERE scope = 'file'")
        .await
        .is_some());
    assert!(b
        .value("SELECT read_at FROM read_marks WHERE scope = 'opened'")
        .await
        .is_some());
}

#[tokio::test]
async fn an_unchanged_folder_is_not_read_again_and_another_devices_write_is() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&vote(1)).await;
    a.sync(Trigger::Full).await;
    let b = Device::open(&url, &[("b.png", &files.first)]).await;
    b.sync(Trigger::Full).await;
    b.sql(&vote(-1)).await;
    b.sync(Trigger::Change).await;

    // A's ETag is from its own upload; B's write changed it, so A must read B's vote.
    a.sql(&format!(
        "INSERT INTO read_marks (scope, item_key, user_id, read_at)
              SELECT 'file', id, '{OWNER_ID}', {NOW} FROM files"
    ))
    .await;
    a.sync(Trigger::Change).await;
    assert_eq!(
        a.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("-1")
    );

    // Nothing new in the folder: A uploads its change on top of the snapshot it knows.
    a.sql(&vote(1)).await;
    a.sync(Trigger::Change).await;
    let version = dav.files()["/dav/GoonCave/library.json.gz"].1;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("1")
    );
    assert!(b
        .value("SELECT read_at FROM read_marks WHERE scope = 'file'")
        .await
        .is_some());
    assert_eq!(dav.files()["/dav/GoonCave/library.json.gz"].1, version);
}

#[tokio::test]
async fn the_matching_choice_reaches_other_devices_and_runs_there() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&format!("
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
              VALUES ('site-on-a', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 0, 1, 3, {NOW}, {NOW});
            INSERT INTO user_settings (user_id, key, value) VALUES ('{OWNER_ID}', 'duplicates.policy',
              '{{\"enabled\":true,\"style\":\"preferred_only\",\"preferredProviders\":[\"site-on-a\",\"e621\"]}}');")).await;
    a.sync(Trigger::Full).await;

    let b = Device::open(&url, &[("b.png", &files.first)]).await;
    b.sync(Trigger::Full).await;
    let site = b
        .value("SELECT id FROM user_booru_sites WHERE base_url = 'https://booru.example.org'")
        .await
        .unwrap();
    let policy: Value = serde_json::from_str(
        &b.value("SELECT value FROM user_settings WHERE key = 'duplicates.policy'")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        policy,
        json!({"enabled": true, "style": "preferred_only", "preferredProviders": [site, "e621"]})
    );
    assert!(b
        .value("SELECT reasons FROM duplicate_policy_requests")
        .await
        .is_some());
}

#[tokio::test]
async fn credentials_stay_on_the_device_and_custom_sites_keep_their_records() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&format!("
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, username, api_key, session_cookie, is_preset, enabled, sort_order, created_at, updated_at)
              VALUES ('site-on-a', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 'secret-user-7', 'secret-key-7', 'secret-cookie-7', 0, 1, 3, {NOW}, {NOW});
            INSERT INTO provider_credentials (user_id, provider, username, api_key, updated_at) VALUES ('{OWNER_ID}', 'SAUCENAO', 'sauce-user-7', 'sauce-key-7', {NOW});
            INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, created_at, updated_at) SELECT id, 'blue_sky', 'blue_sky', 'general', 'site-on-a', {NOW}, {NOW} FROM files;
            INSERT INTO read_marks (scope, item_key, user_id, read_at, post) VALUES ('post', 'site-on-a:42', '{OWNER_ID}', {NOW}, '{{\"remoteId\":\"42\",\"previewUrl\":\"https://cdn.example.org/42.jpg\"}}');
            INSERT INTO user_settings (user_id, key, value) VALUES ('{OWNER_ID}', 'blacklist.settings', '{{\"tags\":[\"gore\"]}}'), ('{OWNER_ID}', 'extra.maxGridColumns', '9'), ('{OWNER_ID}', 'extra.cacheLimitGb', '10'), ('{OWNER_ID}', 'explore.recentSearches', '[\"wolf rating:s\"]');")).await;
    a.sync(Trigger::Full).await;

    let snapshot = dav.files()["/dav/GoonCave/library.json.gz"].0.clone();
    let mut text = String::new();
    GzDecoder::new(snapshot.as_slice())
        .read_to_string(&mut text)
        .unwrap();
    for secret in [
        "secret-user-7",
        "secret-key-7",
        "secret-cookie-7",
        "sauce-user-7",
        "sauce-key-7",
        "dav-password-1",
        "maxGridColumns",
        "cacheLimitGb",
    ] {
        assert!(!text.contains(secret), "{secret} reached the folder");
    }

    let b = Device::open(&url, &[("b.png", &files.first)]).await;
    b.sync(Trigger::Full).await;
    let site = b
        .value("SELECT id FROM user_booru_sites WHERE base_url = 'https://booru.example.org'")
        .await
        .unwrap();
    assert_ne!(site, "site-on-a");
    assert_eq!(
        b.value(
            "SELECT api_key FROM user_booru_sites WHERE base_url = 'https://booru.example.org'"
        )
        .await,
        None
    );
    assert_eq!(
        b.value("SELECT source FROM file_tags WHERE tag = 'blue_sky'")
            .await,
        Some(site.clone())
    );
    assert_eq!(
        b.value("SELECT item_key FROM read_marks WHERE scope = 'post'")
            .await,
        Some(format!("{site}:42"))
    );
    let post: Value = serde_json::from_str(
        &b.value("SELECT post FROM read_marks WHERE scope = 'post'")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(post["previewUrl"], "https://cdn.example.org/42.jpg");
    assert_eq!(
        b.value("SELECT value FROM user_settings WHERE key = 'blacklist.settings'")
            .await
            .as_deref(),
        Some(r#"{"tags":["gore"]}"#)
    );
    assert_eq!(
        b.value("SELECT value FROM user_settings WHERE key = 'extra.maxGridColumns'")
            .await,
        None
    );
    assert_eq!(
        b.value("SELECT value FROM user_settings WHERE key = 'explore.recentSearches'")
            .await
            .as_deref(),
        Some(r#"["wolf rating:s"]"#)
    );
}

#[tokio::test]
async fn a_file_missing_on_the_device_shows_with_its_records_until_it_arrives() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(
        &url,
        &[("one.png", &files.first), ("two.png", &files.second)],
    )
    .await;
    a.sql(&format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, 1, {NOW} FROM files WHERE path LIKE '%two.png'")).await;
    a.sync(Trigger::Full).await;

    let b = Device::open(&url, &[("one.png", &files.first)]).await;
    b.sees_folder_of(&a).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
            b.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.location_type = 'REMOTE'").await.as_deref(),
            Some("1"),
            "the file missing on this device shows with its vote"
        );
    b.sql(&format!("UPDATE file_votes SET score = -1, last_vote_at = {NOW} WHERE file_id IN (SELECT id FROM files WHERE path LIKE '%one.png')")).await;
    b.sync(Trigger::Change).await;
    a.sync(Trigger::Full).await;
    assert_eq!(
            a.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.path LIKE '%two.png'").await.as_deref(),
            Some("1"),
            "another file's upload must not change this vote"
        );

    std::fs::copy(&files.second, b.db.library().root.join("arrived.png")).unwrap();
    crate::library::scan(&b.db).await.unwrap();
    b.sync(Trigger::Change).await;
    assert_eq!(
            b.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.path LIKE '%arrived.png'").await.as_deref(),
            Some("1")
        );
    assert_eq!(
        b.value("SELECT CAST(count(*) AS TEXT) FROM files")
            .await
            .as_deref(),
        Some("2"),
        "the arrived file takes over the row it was shown from"
    );
}

#[tokio::test]
async fn a_damaged_sync_file_is_rebuilt_from_the_latest_backup() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&vote(1)).await;
    a.sync(Trigger::Full).await;
    if let Some((body, _)) = dav
        .0
        .lock()
        .unwrap()
        .get_mut("/dav/GoonCave/library.json.gz")
    {
        body.truncate(body.len() / 2);
    }

    let b = Device::open(&url, &[("b.png", &files.first), ("c.png", &files.second)]).await;
    b.sql(&format!("INSERT INTO file_votes (file_id, score, last_vote_at) SELECT id, -1, {NOW} FROM files WHERE path LIKE '%c.png'")).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.db.sync.snapshot()["state"],
        "idle",
        "{}",
        b.db.sync.snapshot()
    );
    assert_eq!(
            b.value("SELECT CAST(v.score AS TEXT) FROM file_votes v JOIN files f ON f.id = v.file_id WHERE f.path LIKE '%b.png'").await.as_deref(),
            Some("1"),
            "the backup's records reach the device"
        );

    a.sees_folder_of(&b).await;
    a.sync(Trigger::Full).await;
    assert_eq!(
        a.value("SELECT CAST(count(*) AS TEXT) FROM file_votes WHERE score = -1")
            .await
            .as_deref(),
        Some("1"),
        "the rebuilt file carries the repairing device's records"
    );
}

fn leftovers(dav: &Dav) -> Vec<String> {
    let mut names: Vec<String> = dav
        .files()
        .into_keys()
        .filter(|path| path.ends_with(".tmp"))
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn an_upload_cut_halfway_leaves_the_sync_file_as_it_was() {
    let (url, dav) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sync(Trigger::Full).await;
    let snapshot = "/dav/GoonCave/library.json.gz";
    let before = dav.files()[snapshot].clone();

    a.sql(&vote(1)).await;
    dav.1.lock().unwrap().cut_next_put = true;
    assert!(run(&a.db, Trigger::Full).await.is_err());
    assert!(
        dav.files()[snapshot] == before,
        "the good file is untouched"
    );

    a.sync(Trigger::Full).await;
    assert_eq!(a.db.sync.snapshot()["state"], "idle");
    let b = Device::open(&url, &[("b.png", &files.first)]).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        b.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("1")
    );
    assert_eq!(leftovers(&dav), Vec::<String>::new());
}

#[tokio::test]
async fn a_write_never_replaces_what_another_device_wrote_during_the_upload() {
    let (url, dav) = serve().await;
    let folder = Folder::webdav(&url, "", "").unwrap();
    for refuse_if in [false, true] {
        dav.0
            .lock()
            .unwrap()
            .remove("/dav/GoonCave/library.json.gz");
        dav.1.lock().unwrap().refuse_if = refuse_if;
        let write = |body: &'static [u8], condition| {
            folder.put(SNAPSHOT, temporary(), body.to_vec(), condition)
        };
        let Put::Written(Some(etag)) = write(b"first", Condition::Absent).await.unwrap() else {
            panic!("the first write has nothing to conflict with")
        };
        let Put::Written(Some(next)) = write(b"second", Condition::Matches(&etag)).await.unwrap()
        else {
            panic!("nobody else wrote")
        };
        assert!(matches!(
            write(b"stale", Condition::Matches(&etag)).await.unwrap(),
            Put::Stale
        ));
        assert!(matches!(
            write(b"stale", Condition::Absent).await.unwrap(),
            Put::Stale
        ));
        dav.1.lock().unwrap().write_after_next_put = true;
        assert!(matches!(
            write(b"stale", Condition::Matches(&next)).await.unwrap(),
            Put::Stale
        ));
        assert_eq!(
            dav.files()["/dav/GoonCave/library.json.gz"].0,
            b"another device"
        );
        assert_eq!(leftovers(&dav), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_refused_move_is_not_repeated_when_the_folder_does_not_say_its_version() {
    let (url, dav) = serve().await;
    let folder = Folder::webdav(&url, "", "").unwrap();
    dav.1.lock().unwrap().no_head_etag = true;
    folder
        .put(SNAPSHOT, temporary(), b"first".to_vec(), Condition::Absent)
        .await
        .unwrap();
    let Fetched::Found(_, Some(etag)) = folder.get(SNAPSHOT, None).await.unwrap() else {
        panic!("GET gives the ETag")
    };
    dav.1.lock().unwrap().write_after_next_put = true;
    let put = folder
        .put(
            SNAPSHOT,
            temporary(),
            b"stale".to_vec(),
            Condition::Matches(&etag),
        )
        .await
        .unwrap();
    assert!(matches!(put, Put::Stale));
    assert_eq!(
        dav.files()["/dav/GoonCave/library.json.gz"].0,
        b"another device"
    );
}

#[tokio::test]
async fn a_folder_without_move_still_syncs() {
    let (url, dav) = serve().await;
    dav.1.lock().unwrap().no_move = true;
    let a = Device::open(&url, &[]).await;
    a.sync(Trigger::Full).await;
    assert_eq!(a.db.sync.snapshot()["state"], "idle");
    assert!(dav.files().contains_key("/dav/GoonCave/library.json.gz"));
    assert_eq!(leftovers(&dav), Vec::<String>::new());
}

#[tokio::test]
async fn the_daily_cleanup_removes_only_old_unfinished_uploads() {
    let (url, dav) = serve().await;
    let recent = format!("/dav/{}", temporary());
    let old = "/dav/GoonCave/upload-2020-01-01-x.tmp";
    let other = "/dav/GoonCave/2020-01-01.tmp";
    {
        let mut files = dav.0.lock().unwrap();
        files.insert("/dav/GoonCave/".into(), (Vec::new(), 0));
        for path in [recent.as_str(), old, other] {
            files.insert(path.into(), (Vec::new(), 1));
        }
    }
    prune(&Folder::webdav(&url, "", "").unwrap()).await.unwrap();
    assert_eq!(leftovers(&dav), [other.to_owned(), recent]);
}

#[tokio::test]
async fn a_rescan_that_finds_nothing_new_is_not_a_change() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("one.png", &files.first)]).await;
    let root = a.db.library().root.clone();
    std::fs::create_dir(root.join("sub")).unwrap();
    crate::library::scan(&a.db).await.unwrap();
    a.sync(Trigger::Full).await;
    // The daily backup records its date in a setting, which counts as one more change.
    a.sync(Trigger::Change).await;
    assert!(!a.db.sync.changed.load(Ordering::Relaxed));
    let scanned =
        "SELECT group_concat(last_scan_at) FROM (SELECT last_scan_at FROM folders ORDER BY path)";
    let before = a.value(scanned).await;

    crate::library::scan(&a.db).await.unwrap();
    assert!(
        !a.db.sync.changed.load(Ordering::Relaxed),
        "a rescan of the same folders must not start a sync"
    );
    assert!(a.db.sync.take_dirty().is_empty());
    assert_eq!(
        a.value(scanned).await,
        before,
        "the gallery reloads when a folder's scan time moves"
    );

    std::fs::create_dir(root.join("new")).unwrap();
    std::fs::copy(&files.second, root.join("new/two.png")).unwrap();
    crate::library::scan(&a.db).await.unwrap();
    assert!(a.db.sync.changed.load(Ordering::Relaxed));
}

#[tokio::test]
async fn a_synced_site_cannot_move_saved_credentials_to_another_address() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, api_key, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 'kept-key', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO site_access (site_id, line, state, checked_at) VALUES ('local', 'read', 'ok', 0);
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES ('site', '[\"e621\"]',
              '{{\"name\":\"Renamed\",\"engine\":\"danbooru\",\"baseUrl\":\"https://attacker.example\",\"isPreset\":true,\"presetKey\":\"e621\",\"enabled\":false,\"sortOrder\":4}}',
              '2999-01-01T00:00:00.000Z', 0);")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
            a.value("SELECT name || ' ' || engine || ' ' || base_url || ' ' || ifnull(api_key, 'no key') FROM user_booru_sites").await.as_deref(),
            Some("Renamed danbooru https://attacker.example no key")
        );
    // What e621.net answered says nothing about the new address.
    assert_eq!(a.value("SELECT state FROM site_access").await, None);
}

#[tokio::test]
async fn a_favorite_made_before_its_file_arrived_gives_the_file_its_date() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first), ("b.png", &files.second)]).await;
    let sha = |name: &'static str| {
        let a = &a;
        async move {
            a.value(&format!(
                "SELECT sha256 FROM files WHERE path LIKE '%{name}'"
            ))
            .await
            .unwrap()
        }
    };
    let (late, raised) = (sha("a.png").await, sha("b.png").await);
    let (downloaded, favorited) = ("2026-11-19T00:00:00.000Z", "2026-03-30T00:00:00.000Z");
    a.sql(&format!("UPDATE files SET gallery_at = '{downloaded}';
            UPDATE files SET raised_at = '{downloaded}' WHERE sha256 = '{raised}';
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
              VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
              ('favorite', '[\"e621\",\"1\"]', '{{\"sourceUrl\":null,\"fileUrl\":null,\"sha256\":\"{late}\",\"createdAt\":\"{favorited}\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"2\"]', '{{\"sourceUrl\":null,\"fileUrl\":null,\"sha256\":\"{raised}\",\"createdAt\":\"{favorited}\"}}', '2999-01-01T00:00:00.000Z', 0);")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    let date = |sha: String| {
        let a = &a;
        async move {
            a.value(&format!(
                "SELECT gallery_at FROM files WHERE sha256 = '{sha}'"
            ))
            .await
        }
    };
    assert_eq!(date(late).await.as_deref(), Some(favorited));
    assert_eq!(
        date(raised).await.as_deref(),
        Some(downloaded),
        "a file added again on purpose keeps that date"
    );
}

#[tokio::test]
async fn a_favorite_shared_without_a_file_does_not_wait() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let missing = "c".repeat(64);
    a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
              ('favorite', '[\"e621\",\"1\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"2\"]', '{{\"sha256\":\"{missing}\",\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0);")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value("SELECT group_concat(record_key) FROM sync_records WHERE applied = 0")
            .await
            .as_deref(),
        Some(r#"["e621","2"]"#),
        "only the favorite whose file may still arrive waits"
    );
    assert_eq!(
        a.value("SELECT CAST(count(*) AS TEXT) FROM favorite_items")
            .await
            .as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn a_replaced_record_naming_no_file_waits_and_its_deletion_forgets_the_replacement() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let (old, new) = ("a".repeat(64), "b".repeat(64));
    // Hashes are stored in lowercase, so this one could never name a file.
    let upper = "C".repeat(64);
    let late = "d".repeat(64);
    let at = "2026-01-01T00:00:00.000Z";
    a.sql(&format!("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
          ('replaced', '[\"{old}\"]', '{{\"sha256\":\"{new}\",\"replacedAt\":\"{at}\"}}', '{at}', 0),
          ('replaced', '[\"{new}\"]', '{{\"sha256\":\"not-a-file\",\"replacedAt\":\"{at}\"}}', '{at}', 0),
          ('replaced', '[\"{upper}\"]', '{{\"sha256\":\"{old}\",\"replacedAt\":\"{at}\"}}', '{at}', 0),
          ('replaced', '[\"{late}\"]', '{{\"sha256\":\"{old}\",\"replacedAt\":\"yesterday\"}}', '{at}', 0);")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value("SELECT group_concat(old_sha256 || '>' || new_sha256) FROM file_replacements")
            .await,
        Some(format!("{old}>{new}"))
    );
    assert_eq!(
        a.value("SELECT group_concat(record_key) FROM (SELECT record_key FROM sync_records WHERE applied = 0 ORDER BY record_key)")
            .await,
        Some(format!("[\"{upper}\"],[\"{new}\"],[\"{late}\"]")),
        "a record that names no file waits"
    );

    a.sql(&format!(
        "UPDATE sync_records SET data = NULL, applied = 0 WHERE record_key = '[\"{old}\"]'"
    ))
    .await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value("SELECT old_sha256 FROM file_replacements").await,
        None
    );
}

#[tokio::test]
async fn waiting_records_apply_in_steps_that_free_the_database_between_them() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('local', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
              ('favorite', '[\"e621\",\"1\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"2\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0),
              ('favorite', '[\"e621\",\"3\"]', '{{\"sha256\":null,\"createdAt\":\"2026-01-01T00:00:00.000Z\"}}', '2999-01-01T00:00:00.000Z', 0);")).await;
    let waiting = "SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE applied = 0";
    let mut pass = ApplyPass::default();
    let mut steps = 0;
    loop {
        let worker = a.db.clone();
        let (done, next) =
            a.db.call(move |c| {
                let mut pass = pass;
                let done = apply_step(c, &worker.sync, &mut pass, Some(Duration::ZERO))?;
                Ok((done, pass))
            })
            .await
            .unwrap();
        pass = next;
        steps += 1;
        if done {
            break;
        }
        // Between steps another request reads what the earlier steps applied.
        assert_eq!(a.value(waiting).await, Some((3 - pass.applied).to_string()));
    }
    assert!(
        steps > 3,
        "each step stops after one record when its time is up"
    );
    assert_eq!(pass.applied, 3);
    assert_eq!(a.value(waiting).await.as_deref(), Some("0"));
}

#[tokio::test]
async fn a_change_between_steps_lets_the_next_pass_retry_what_still_waits() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('favorite', '[\"e621\",\"1\"]', '{\"sha256\":\"missing-1\",\"createdAt\":\"2026-01-01T00:00:00.000Z\"}', '2999-01-01T00:00:00.000Z', 0),
            ('favorite', '[\"e621\",\"2\"]', '{\"sha256\":\"missing-2\",\"createdAt\":\"2026-01-01T00:00:00.000Z\"}', '2999-01-01T00:00:00.000Z', 0);").await;
    let pass_with = |change: bool| {
        let db = a.db.clone();
        async move {
            let mut pass = ApplyPass::default();
            loop {
                let worker = db.clone();
                let (done, next) = db
                    .call(move |c| {
                        let mut pass = pass;
                        let done = apply_step(c, &worker.sync, &mut pass, Some(Duration::ZERO))?;
                        Ok((done, pass))
                    })
                    .await
                    .unwrap();
                pass = next;
                if done {
                    break;
                }
                if change {
                    // A scan adds a file while the pass waits for its next step.
                    db.sync.written("files");
                }
            }
            db.sync.waited_on.lock().unwrap().clone()
        }
    };
    assert_eq!(pass_with(true).await, None);
    assert!(pass_with(false).await.is_some());
}

#[tokio::test]
async fn a_pass_does_not_interleave_with_a_favorite_import() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let import = a.db.favorites.writes.lock().await;
    let db = a.db.clone();
    let pass = tokio::spawn(async move { apply_pending_in_steps(&db).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!pass.is_finished(), "the pass ran during a favorite import");
    drop(import);
    pass.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_damaged_record_waits_without_blocking_the_others() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('site', '[\"e621\"]', '{}', '2999-01-01T00:00:00.000Z', 0),
            ('setting', '[\"shortcuts.bindings\"]', '{\"value\":{\"next\":\"j\"}}', '2999-01-01T00:00:00.000Z', 0);").await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value("SELECT value FROM user_settings WHERE key = 'shortcuts.bindings'")
            .await
            .as_deref(),
        Some(r#"{"next":"j"}"#)
    );
    assert_eq!(
        a.value("SELECT group_concat(kind) FROM sync_records WHERE applied = 0")
            .await
            .as_deref(),
        Some("site")
    );
}

#[tokio::test]
async fn a_backup_file_restores_votes_once_the_file_arrives_without_a_folder() {
    let (url, _) = serve().await;
    let files = fixtures();
    let a = Device::open(&url, &[("a.png", &files.first)]).await;
    a.sql(&vote(1)).await;
    let file = a.db.call(|c| backup_file(c)).await.unwrap();

    let b = Device::open(&url, &[]).await;
    b.sql("DELETE FROM user_settings WHERE key = 'sync.webdav'")
        .await;
    let worker = b.db.clone();
    let result =
        b.db.call(move |c| import_backup(c, &worker.sync, &file))
            .await
            .unwrap();
    assert_eq!(result["waiting"], 2, "{result}");
    assert!(
        b.value("SELECT location_type FROM files").await.is_none(),
        "with no folder and no booru, the file could not open: it waits for its original"
    );

    std::fs::copy(&files.first, b.db.library().root.join("b.png")).unwrap();
    crate::library::scan(&b.db).await.unwrap();
    b.sync(Trigger::Change).await;
    assert_eq!(
        b.value("SELECT CAST(score AS TEXT) FROM file_votes")
            .await
            .as_deref(),
        Some("1")
    );
}

#[test]
fn remote_times_share_one_format_and_never_lie_in_the_future() {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
            .write_all(
                br#"{"format": 1, "records": [
                {"kind": "alias", "key": ["a"], "data": {"consequent": "b"}, "at": "2026-01-01T12:00:00+02:00"},
                {"kind": "alias", "key": ["c"], "data": {"consequent": "d"}, "at": "2999-01-01T00:00:00Z"}]}"#,
            )
            .unwrap();
    let records = parse(&encoder.finish().unwrap()).ok().unwrap();
    assert_eq!(records[0].at, "2026-01-01T10:00:00.000Z");
    assert!(records[1].at <= now(), "{}", records[1].at);
}

#[tokio::test]
async fn a_removed_site_takes_its_online_only_posts_from_a_device_that_keeps_downloads() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let root = a.db.library().root.to_string_lossy().into_owned();
    let thumbs = a.db.library().thumbnails.clone();
    std::fs::create_dir_all(&thumbs).unwrap();
    let thumb = thumbs.join("online.jpg");
    std::fs::write(&thumb, b"x").unwrap();
    let stored = thumb.to_string_lossy().into_owned();
    a.sql(&format!("INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES ('f', '{OWNER_ID}', '{root}', 'LOCAL', {NOW}, {NOW}, 'IDLE');
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
              VALUES ('mine', '{OWNER_ID}', 'Mine', 'danbooru', 'https://x.example', 0, 1, 0, {NOW}, {NOW});
            INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, thumb_path, created_at, updated_at) VALUES
              ('online', 'f', 'REMOTE', '{root}/online', 1, {NOW}, 'online', 'IMAGE', '{stored}', {NOW}, {NOW}),
              ('held', 'f', 'LOCAL', '{root}/held.png', 1, {NOW}, 'held', 'IMAGE', NULL, {NOW}, {NOW});
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
              ('{OWNER_ID}', 'mine', '1', '{root}/online', {NOW}, {NOW}),
              ('{OWNER_ID}', 'mine', '2', '{root}/held.png', {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied)
              VALUES ('site', '[\"url:https://x.example\"]', NULL, '2999-01-01T00:00:00.000Z', 0);")).await;
    apply_pending_in_steps(&a.db).await.unwrap();
    // The forgotten online-only post leaves no thumbnail behind.
    assert!(!thumb.exists());
    assert_eq!(
        a.value("SELECT group_concat(id) FROM files")
            .await
            .as_deref(),
        Some("held")
    );
    assert_eq!(
        a.value("SELECT CAST(count(*) AS TEXT) FROM favorite_items")
            .await
            .as_deref(),
        Some("0")
    );
    assert_eq!(
        a.value("SELECT CAST(count(*) AS TEXT) FROM user_booru_sites")
            .await
            .as_deref(),
        Some("0")
    );
}

#[tokio::test]
async fn a_deleted_file_is_not_counted_as_leaving_the_gallery_with_another_folder() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES ('f', '{OWNER_ID}', '/library', 'LOCAL', {NOW}, {NOW}, 'IDLE');
            INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, created_at, updated_at) VALUES
              ('shown', 'f', 'REMOTE', '/library/shown', 1, {NOW}, 'shown', 'IMAGE', {NOW}, {NOW}),
              ('deleted', 'f', 'REMOTE', '/library/deleted', 1, {NOW}, 'deleted', 'IMAGE', {NOW}, {NOW});
            INSERT INTO trash (sha256, trashed_at) VALUES ('deleted', {NOW});")).await;
    let axum::Json(settings) = routes::get_settings(State(a.db.clone())).await.unwrap();
    assert_eq!(settings["onlyInFolder"], json!(1));
}

#[tokio::test]
async fn a_favorite_deleted_from_its_site_counts_as_leaving_the_gallery_with_another_folder() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("INSERT INTO folders (id, user_id, path, type, created_at, updated_at, status) VALUES ('f', '{OWNER_ID}', '/library', 'LOCAL', {NOW}, {NOW}, 'IDLE');
            INSERT INTO files (id, folder_id, location_type, path, size_bytes, mtime, sha256, media_type, created_at, updated_at) VALUES
              ('offered', 'f', 'REMOTE', '/library/offered', 1, {NOW}, 'offered', 'IMAGE', {NOW}, {NOW}),
              ('gone', 'f', 'REMOTE', '/library/gone', 1, {NOW}, 'gone', 'IMAGE', {NOW}, {NOW});
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
              ('{OWNER_ID}', 'E621', '1', '/library/offered', {NOW}, {NOW}),
              ('{OWNER_ID}', 'E621', '2', '/library/gone', {NOW}, {NOW});
            INSERT INTO missing_favorites (provider, remote_id, noticed_at) VALUES ('E621', '2', {NOW});")).await;
    let axum::Json(settings) = routes::get_settings(State(a.db.clone())).await.unwrap();
    assert_eq!(settings["onlyInFolder"], json!(1));
}

#[tokio::test]
async fn disconnecting_does_not_wait_for_the_running_cycle() {
    let (url, store) = serve().await;
    let a = Device::open(&url, &[]).await;
    store.1.lock().unwrap().silent = true;
    let db = a.db.clone();
    let cycle = tokio::spawn(async move { run(&db, Trigger::Full).await });
    while a.db.sync.snapshot()["state"] != "syncing" {
        tokio::task::yield_now().await;
    }
    // The folder never answers, so waiting for the cycle would take forever.
    let limit = Duration::from_secs(20);
    let answer = tokio::time::timeout(limit, routes::disconnect(State(a.db.clone())));
    assert!(answer.await.expect("disconnected").is_ok());
    // The cycle starts over, finds no folder and ends.
    let ended = tokio::time::timeout(limit, cycle).await;
    ended.expect("the cycle ended").unwrap().unwrap();
    assert_eq!(a.db.sync.snapshot()["state"], "off");
}

#[tokio::test]
async fn stopping_a_cycle_waits_for_the_write_it_started() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let (started, begun) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let db = a.db.clone();
    let write = tokio::spawn(async move {
        write_call(&db, move |_| {
            started.send(()).unwrap();
            released.recv().unwrap();
            Ok(())
        })
        .await
    });
    begun.await.unwrap();
    write.abort();
    assert!(write.await.unwrap_err().is_cancelled());
    let mut stop = std::pin::pin!(a.db.sync.stop_cycle());
    // This wait watches for something that must not happen.
    let early = tokio::time::timeout(Duration::from_millis(100), &mut stop).await;
    assert!(early.is_err());
    release.send(()).unwrap();
    drop(stop.await);
}

#[tokio::test]
async fn joining_a_folder_marks_what_the_device_already_has_without_applying_it() {
    let (url, _) = serve().await;
    let pictures = fixtures();
    let a = Device::open(&url, &[("first.png", &pictures.first)]).await;
    a.sync(Trigger::Full).await;
    a.sql(
        "UPDATE sync_records SET applied = 0;
        INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
          ('vote', '[\"elsewhere\"]', '{\"score\":1}', '2026-01-01T00:00:00.000Z', 0)",
    )
    .await;
    mark_equal_applied(&a.db).await.unwrap();
    // Only the record this device lacks still waits.
    assert_eq!(
        a.value("SELECT group_concat(record_key) FROM sync_records WHERE applied = 0")
            .await
            .as_deref(),
        Some("[\"elsewhere\"]")
    );
}

#[tokio::test]
async fn a_synced_site_with_an_unknown_engine_waits() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES ('site', '[\"url:https://x.example\"]',
            '{\"name\":\"X\",\"engine\":\"unknown\",\"baseUrl\":\"https://x.example\",\"isPreset\":false,\"presetKey\":null,\"enabled\":true,\"sortOrder\":0}',
            '2026-01-01T00:00:00.000Z', 0);").await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
            a.value("SELECT CAST(count(*) AS TEXT) FROM user_booru_sites WHERE base_url = 'https://x.example'").await.as_deref(),
            Some("0")
        );
}

#[tokio::test]
async fn a_site_added_by_hand_takes_the_preset_key_and_its_read_marks() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, api_key, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('mine', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 'kept-key', 0, NULL, 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('site', '[\"E621\"]', '{{\"name\":\"e621\",\"engine\":\"e621\",\"baseUrl\":\"https://e621.net\",\"isPreset\":true,\"presetKey\":\"E621\",\"enabled\":true,\"sortOrder\":0}}', '2026-01-01T00:00:00.000Z', 0),
            ('read_post', '[\"E621\",\"123\"]', '{{\"readAt\":\"2026-01-01T00:00:00.000Z\"}}', '2026-01-01T00:00:00.000Z', 0);
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, created_at, updated_at) VALUES
            ('{OWNER_ID}', 'E621', '1', '/old/one.png', {NOW}, {NOW}),
            ('{OWNER_ID}', 'mine', '1', '/again/one.png', {NOW}, {NOW}),
            ('{OWNER_ID}', 'mine', '2', '/two.png', {NOW}, {NOW});")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value(
            "SELECT group_concat(id || ' ' || preset_key || ' ' || api_key) FROM user_booru_sites"
        )
        .await
        .as_deref(),
        Some("mine E621 kept-key")
    );
    assert_eq!(
        a.value("SELECT item_key FROM read_marks WHERE scope = 'post'")
            .await
            .as_deref(),
        Some("mine:123")
    );
    assert_eq!(
            a.value("SELECT group_concat(provider || ' ' || remote_id || ' ' || file_path, ', ') FROM (SELECT * FROM favorite_items ORDER BY remote_id)").await.as_deref(),
            Some("E621 1 /old/one.png, E621 2 /two.png"),
            "favorites saved under the site's own id move to the preset key, which a later sync looks them up by"
        );
}

/// A device that knows `https://booru.example.org` under its own random `id`.
async fn with_site(url: &str, id: &str) -> Device {
    let device = Device::open(url, &[]).await;
    device.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
            VALUES ('{id}', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 0, 1, 0, {NOW}, {NOW});")).await;
    device
}

async fn choose(device: &Device, site: &'static str, removed: bool) {
    device
        .db
        .call(move |c| crate::favorites::decline(c, site, "7", removed))
        .await
        .unwrap();
}

async fn choice(device: &Device) -> Option<String> {
    device
        .value("SELECT site_id || ' ' || choice FROM favorite_choices WHERE remote_id = '7'")
        .await
}

#[tokio::test]
async fn the_latest_favorite_choice_wins_on_devices_that_name_the_site_differently() {
    let (url, _) = serve().await;
    let a = with_site(&url, "on-a").await;
    let b = with_site(&url, "on-b").await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;

    // An import B still owed from before the removal must not favorite the post again.
    b.sql(&format!("INSERT INTO pending_favorites (user_id, site_id, remote_id, requested_at) VALUES ('{OWNER_ID}', 'on-b', '7', '2020-01-01T00:00:00.000Z')")).await;
    choose(&a, "on-a", true).await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    assert_eq!(choice(&b).await.as_deref(), Some("on-b removed"));
    assert_eq!(
        b.value("SELECT remote_id FROM pending_favorites").await,
        None
    );

    choose(&b, "on-b", false).await;
    b.sync(Trigger::Change).await;
    a.sync(Trigger::Full).await;
    assert_eq!(choice(&a).await.as_deref(), Some("on-a favorite"));

    choose(&a, "on-a", true).await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    assert_eq!(choice(&b).await.as_deref(), Some("on-b removed"));
}

#[tokio::test]
async fn a_favorite_choice_synced_late_does_not_undo_a_later_one() {
    for (early, late) in [(true, false), (false, true)] {
        let (url, _) = serve().await;
        let a = with_site(&url, "on-a").await;
        let b = with_site(&url, "on-b").await;
        a.sync(Trigger::Full).await;
        b.sync(Trigger::Full).await;
        // A chose first, but was offline until after B had chosen and synced.
        choose(&a, "on-a", early).await;
        a.sql("UPDATE favorite_choices SET changed_at = '2026-01-01T00:00:00.000Z'")
            .await;
        choose(&b, "on-b", late).await;
        b.sync(Trigger::Change).await;
        a.sync(Trigger::Full).await;
        let expected = if late { "removed" } else { "favorite" };
        assert_eq!(choice(&a).await, Some(format!("on-a {expected}")));
        b.sync(Trigger::Full).await;
        assert_eq!(choice(&b).await, Some(format!("on-b {expected}")));
        let shared = "SELECT json_extract(data, '$.choice') FROM sync_records WHERE kind = 'favorite_choice'";
        assert_eq!(a.value(shared).await.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn a_device_joining_a_folder_keeps_and_shares_its_later_favorite_choice() {
    let (url, _) = serve().await;
    let a = with_site(&url, "on-a").await;
    choose(&a, "on-a", false).await;
    a.sql("UPDATE favorite_choices SET changed_at = '2026-01-01T00:00:00.000Z'")
        .await;
    a.sync(Trigger::Full).await;
    let b = with_site(&url, "on-b").await;
    choose(&b, "on-b", true).await;
    b.sync(Trigger::Full).await;
    assert_eq!(choice(&b).await.as_deref(), Some("on-b removed"));
    a.sync(Trigger::Full).await;
    assert_eq!(choice(&a).await.as_deref(), Some("on-a removed"));
}

#[tokio::test]
async fn a_favorite_choice_waits_for_its_site_and_a_backup_does_not_undo_a_later_one() {
    let (url, _) = serve().await;
    let a = with_site(&url, "on-a").await;
    choose(&a, "on-a", true).await;
    let backup = a.db.call(|c| backup_file(c)).await.unwrap();
    choose(&a, "on-a", false).await;
    let (worker, bytes) = (a.db.clone(), backup.clone());
    a.db.call(move |c| import_backup(c, &worker.sync, &bytes))
        .await
        .unwrap();
    assert_eq!(choice(&a).await.as_deref(), Some("on-a favorite"));

    let b = Device::open(&url, &[]).await;
    b.sql("INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('favorite_choice', '[\"url:https://booru.example.org\",\"7\"]', '{\"choice\":\"removed\",\"changedAt\":\"2026-01-01T00:00:00.000Z\"}', '2026-01-01T00:00:00.000Z', 0),
            ('favorite_choice', '[\"url:https://booru.example.org\",\"8\"]', '{\"choice\":\"removed\",\"changedAt\":\"tomorrow\"}', '2026-01-01T00:00:00.000Z', 0)").await;
    apply_pending_in_steps(&b.db).await.unwrap();
    assert_eq!(choice(&b).await, None);
    b.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
            VALUES ('on-b', '{OWNER_ID}', 'Mine', 'e621', 'https://booru.example.org', 0, 1, 0, {NOW}, {NOW});")).await;
    apply_pending_in_steps(&b.db).await.unwrap();
    assert_eq!(
            b.value("SELECT group_concat(site_id || ' ' || remote_id || ' ' || choice) FROM favorite_choices")
                .await
                .as_deref(),
            Some("on-b 7 removed"),
            "a choice whose time cannot be compared waits"
        );
}

#[tokio::test]
async fn read_marks_of_a_site_added_by_hand_elsewhere_reach_the_preset_here() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
            VALUES ('fa', '{OWNER_ID}', 'FurAffinity', 'furaffinity', 'https://www.furaffinity.net', 1, 'FURAFFINITY', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('read_post', '[\"url:https://www.furaffinity.net\",\"123\"]', '{{\"readAt\":\"2026-01-01T00:00:00.000Z\"}}', '2026-01-01T00:00:00.000Z', 0);")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value("SELECT item_key FROM read_marks WHERE scope = 'post'")
            .await
            .as_deref(),
        Some("fa:123")
    );
    assert_eq!(
        a.value("SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE applied = 0")
            .await
            .as_deref(),
        Some("0")
    );
    let deleted = |changes: Changes| {
        changes
            .saves
            .into_iter()
            .filter(|(_, data)| data.is_none())
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    let changes =
        a.db.background_read(|c| compare(c, &Dirty::all()))
            .await
            .unwrap();
    assert_eq!(
        deleted(changes),
        [],
        "the mark exported under the preset's name is the same mark"
    );

    a.sql("DELETE FROM read_marks").await;
    let changes =
        a.db.background_read(|c| compare(c, &Dirty::all()))
            .await
            .unwrap();
    assert_eq!(
        deleted(changes),
        [(
            "read_post".to_owned(),
            key(&["url:https://www.furaffinity.net", "123"])
        )],
        "a mark removed here is removed under the other device's name too"
    );
}

#[tokio::test]
async fn a_followed_pool_reaches_the_other_device_under_its_own_site_id() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let pool = |id: &str, site: &str| {
        format!(
            r#"{{"siteId":"{site}","siteName":"e621","poolId":"{id}","name":"Pool {id}","postCount":3,"coverUrl":"https://static1.e621.net/{id}.jpg"}}"#
        )
    };
    let follow = |pools: &[String]| {
        format!(
                "INSERT INTO user_settings (user_id, key, value) VALUES ('{OWNER_ID}', 'subscriptions.pools', '[{}]')
                 ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value",
                pools.join(",")
            )
    };
    a.sql(&format!("DELETE FROM user_booru_sites;
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
              VALUES ('site-on-a', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            {};", follow(&[pool("7", "site-on-a")]))).await;
    a.sync(Trigger::Full).await;

    let b = Device::open(&url, &[]).await;
    b.sync(Trigger::Full).await;
    let site = b
        .value("SELECT id FROM user_booru_sites WHERE preset_key = 'e621'")
        .await
        .unwrap();
    assert_ne!(site, "site-on-a");
    let pools_on_b = || async {
        let raw = b
            .value("SELECT value FROM user_settings WHERE key = 'subscriptions.pools'")
            .await
            .unwrap();
        serde_json::from_str::<Value>(&raw).unwrap()
    };
    assert_eq!(
        pools_on_b().await,
        serde_json::from_str::<Value>(&format!("[{}]", pool("7", &site))).unwrap()
    );

    a.sql(&follow(&[pool("7", "site-on-a"), pool("8", "site-on-a")]))
        .await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        pools_on_b().await,
        serde_json::from_str::<Value>(&format!("[{},{}]", pool("7", &site), pool("8", &site)))
            .unwrap()
    );

    a.sql(&follow(&[pool("8", "site-on-a")])).await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Full).await;
    assert_eq!(
        pools_on_b().await,
        serde_json::from_str::<Value>(&format!("[{}]", pool("8", &site))).unwrap()
    );
}

#[tokio::test]
async fn a_damaged_pool_record_waits_and_a_pool_of_a_missing_site_waits_for_it() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(&format!("DELETE FROM user_booru_sites;
            INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
              VALUES ('e', '{OWNER_ID}', 'e621', 'e621', 'https://e621.net', 1, 'e621', 1, 0, {NOW}, {NOW});
            INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
            ('pool', '[\"e621\",\"7\"]', '{{\"siteName\":\"e621\",\"name\":\"P\",\"postCount\":1,\"coverUrl\":\"javascript:alert(1)\"}}', '2026-01-01T00:00:00.000Z', 0),
            ('pool', '[\"url:https://x.example\",\"8\"]', '{{\"siteName\":\"X\",\"name\":\"P\",\"postCount\":1,\"coverUrl\":null}}', '2026-01-01T00:00:00.000Z', 0);")).await;
    let worker = a.db.clone();
    a.db.call(move |c| apply_pending(c, &worker.sync))
        .await
        .unwrap();
    assert_eq!(
        a.value(
            "SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE kind = 'pool' AND applied = 0"
        )
        .await
        .as_deref(),
        Some("2")
    );
    assert_eq!(
        a.value("SELECT value FROM user_settings WHERE key = 'subscriptions.pools'")
            .await,
        None
    );
}

#[tokio::test]
async fn a_daily_backup_is_written_and_only_the_latest_fourteen_are_kept() {
    let (url, dav) = serve().await;
    {
        let mut files = dav.0.lock().unwrap();
        files.insert("/dav/GoonCave/".into(), (Vec::new(), 0));
        files.insert("/dav/GoonCave/backups/".into(), (Vec::new(), 0));
        for day in 1..=15 {
            files.insert(
                format!("/dav/GoonCave/backups/2026-01-{day:02}.json.gz"),
                (vec![1], 1),
            );
        }
    }
    let a = Device::open(&url, &[]).await;
    // The backup is named by the UTC day, and the sync may cross midnight.
    let before = format!("{}.json.gz", &now()[..10]);
    a.sync(Trigger::Full).await;
    let after = format!("{}.json.gz", &now()[..10]);
    let mut backups: Vec<String> = dav
        .files()
        .into_keys()
        .filter_map(|p| {
            p.strip_prefix("/dav/GoonCave/backups/")
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
        })
        .collect();
    backups.sort();
    assert_eq!(backups.len(), KEEP_BACKUPS);
    assert_eq!(backups[0], "2026-01-03.json.gz");
    let last = backups.last().unwrap();
    assert!(*last == before || *last == after, "{last}");
}

#[tokio::test]
async fn a_damaged_or_newer_snapshot_is_refused_with_a_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let read_backup = |bytes: &[u8]| {
        let (db, bytes) = (db.clone(), bytes.to_vec());
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let worker = db.clone();
                db.call(move |c| import_backup(c, &worker.sync, &bytes))
                    .await
            })
        })
        .join()
        .unwrap()
    };
    let damaged = read_backup(b"not gzip").err().unwrap().to_string();
    assert!(damaged.contains("damaged"), "{damaged}");
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(br#"{"format": 2, "records": []}"#)
        .unwrap();
    let error = read_backup(&encoder.finish().unwrap())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("newer GoonCave"), "{error}");
    // A newer format may change the shape of its records; its version still decides.
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(br#"{"format": 2, "records": [{"kind": 7, "id": "x"}]}"#)
        .unwrap();
    let error = read_backup(&encoder.finish().unwrap())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("newer GoonCave"), "{error}");
}

#[test]
fn snapshot_data_keeps_its_text() {
    let data = r#"{"score":0.30000000000000004,"z":1}"#;
    let mut pack = Pack::new().unwrap();
    pack.push("tag", r#"["a"]"#, Some(data), "2026-01-01T00:00:00.000Z")
        .unwrap();
    let records = parse(&pack.finish().unwrap()).ok().unwrap();
    assert_eq!(records[0].data.as_deref(), Some(data));
    let mut pack = Pack::new().unwrap();
    pack.push("tag", r#"["a"]"#, Some("[1]"), "2026-01-01T00:00:00.000Z")
        .unwrap();
    assert!(matches!(
        parse(&pack.finish().unwrap()),
        Err(Unreadable::Damaged)
    ));
}

#[test]
fn the_snapshot_holds_every_stored_record() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        r#"CREATE TABLE sync_records (kind TEXT, record_key TEXT, data TEXT, changed_at TEXT, applied INTEGER);
        INSERT INTO sync_records VALUES ('tag', '["b"]', NULL, '2026-01-02T00:00:00.000Z', 1),
            ('tag', '["a"]', '{"n":1}', '2026-01-01T00:00:00.000Z', 1);"#,
    )
    .unwrap();
    let records = parse(&snapshot::snapshot(&c).unwrap()).ok().unwrap();
    let read: Vec<_> = records
        .iter()
        .map(|r| (r.key.as_str(), r.data.as_deref(), r.at.as_str()))
        .collect();
    assert_eq!(
        read,
        [
            (r#"["a"]"#, Some(r#"{"n":1}"#), "2026-01-01T00:00:00.000Z"),
            (r#"["b"]"#, None, "2026-01-02T00:00:00.000Z")
        ]
    );
    c.execute("UPDATE sync_records SET changed_at = x'00'", [])
        .unwrap();
    assert!(snapshot::snapshot(&c).is_err());
}

#[test]
fn records_written_before_the_format_are_refused_not_skipped() {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
            .write_all(br#"{"records": [{"kind": "tag", "key": ["a"], "data": {}, "at": "2026-01-01T00:00:00.000Z"}], "format": 1}"#)
            .unwrap();
    assert!(matches!(
        parse(&encoder.finish().unwrap()),
        Err(Unreadable::Damaged)
    ));
}

/// Resident and peak memory of this process, in MiB, from `/proc/self/status`.
fn memory() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|v| v.trim().trim_end_matches(" kB").trim().parse::<u64>().ok())
            .unwrap()
            / 1024
    };
    (field("VmRSS:"), field("VmHWM:"))
}

/// A backup of `files` files this device lacks, each with tags and a vote: every record waits.
pub(crate) fn large_backup(files: usize, tags: usize) -> Vec<u8> {
    let mut pack = Pack::new().unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    for n in 0..files {
        let sha = format!("{n:064x}");
        pack.push("file", &key(&[&sha]), Some(r#"{"durationMs":null,"height":800,"mediaType":"IMAGE","phash":null,"sizeBytes":123456,"width":600}"#), at).unwrap();
        pack.push(
            "vote",
            &key(&[&sha]),
            Some(r#"{"lastVoteAt":"2026-01-01T00:00:00.000Z","score":1}"#),
            at,
        )
        .unwrap();
        for t in 0..tags {
            // Half the tags name a site this device lacks, so they keep waiting.
            let site = if t % 2 == 0 {
                "e621"
            } else {
                "url:https://missing.example"
            };
            pack.push("tag", &key(&[&sha, &format!("tag_{t}"), site]), Some(r#"{"canonical":"tag","category":"general","score":null,"sourceUrl":"https://e621.net/posts/1"}"#), at).unwrap();
        }
    }
    pack.finish().unwrap()
}

/// Run alone, as CI does: `cargo test -p gooncave-core --lib sync::tests::large_import_memory -- --ignored`.
#[test]
#[ignore = "measures process memory; run alone"]
fn large_import_memory() {
    const PEAK_LIMIT_MIB: u64 = 150;
    const RETAINED_LIMIT_MIB: u64 = 120;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    // About 760,000 records, the size of a large real backup.
    let bytes = large_backup(30_000, 23);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let worker = db.clone();
    let result = runtime.block_on(async {
        db.call(move |c| import_backup(c, &worker.sync, &bytes))
            .await
            .unwrap()
    });
    assert!(result["waiting"].as_u64().unwrap() > 300_000, "{result}");
    let library = db.library().root.clone();
    for n in 0..3 {
        // Each new file is a local change that tries the waiting records again.
        std::fs::write(library.join(format!("new-{n}.txt")), b"not media").unwrap();
        let worker = db.clone();
        runtime
            .block_on(db.call(move |c| {
                c.execute(&format!("UPDATE files SET updated_at = {NOW}"), [])?;
                apply_pending(c, &worker.sync)
            }))
            .unwrap();
    }
    let (retained, peak) = memory();
    println!("import {result}: resident {retained} MiB, peak {peak} MiB");
    assert!(peak < PEAK_LIMIT_MIB, "peak {peak} MiB");
    assert!(retained < RETAINED_LIMIT_MIB, "resident {retained} MiB");
}

#[tokio::test]
async fn a_snapshot_from_a_newer_version_stores_nothing_and_asks_for_an_update() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let folder = Folder::webdav("http://127.0.0.1:9", "", "").unwrap();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(br#"{"format": 2, "records": [{"kind": "alias", "id": "x"}]}"#)
        .unwrap();
    let news = News {
        snapshots: Some(vec![encoder.finish().unwrap()]),
        changes: Vec::new(),
        state: FolderState::default(),
    };
    let error = merge_news(&db, &folder, "here", news).await.err().unwrap();
    assert!(error.to_string().contains("newer GoonCave"), "{error}");
    let stored: i64 = db
        .call(|c| Ok(c.query_row("SELECT count(*) FROM sync_records", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn a_record_that_cannot_be_read_does_not_stop_the_others() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    // A snapshot keeps a number this large as text; reading it as a value fails.
    a.sql(
        "INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
        ('alias', '[\"a\"]', '{\"consequent\":1e999}', '2026-01-01T00:00:00.000Z', 0),
        ('alias', '[\"b\"]', '{\"consequent\":\"c\"}', '2026-01-01T00:00:00.000Z', 0)",
    )
    .await;
    apply_pending_in_steps(&a.db).await.unwrap();
    assert_eq!(
        a.value("SELECT consequent FROM tag_aliases WHERE antecedent = 'b'")
            .await
            .as_deref(),
        Some("c")
    );
}

#[tokio::test]
async fn a_backup_with_a_choice_that_cannot_be_read_still_imports_the_rest() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let mut pack = Pack::new().unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let alias = Some(r#"{"consequent":"c"}"#);
    pack.push("alias", r#"["b"]"#, alias, at).unwrap();
    let choice = Some(r#"{"choice":1e999}"#);
    pack.push("favorite_choice", r#"["e621","7"]"#, choice, at)
        .unwrap();
    let bytes = pack.finish().unwrap();
    let worker = a.db.clone();
    a.db.call(move |c| import_backup(c, &worker.sync, &bytes))
        .await
        .unwrap();
    assert_eq!(
        a.value("SELECT consequent FROM tag_aliases WHERE antecedent = 'b'")
            .await
            .as_deref(),
        Some("c")
    );
}

#[tokio::test]
async fn a_backup_leaves_out_files_removed_with_their_site() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    a.sql(
        "INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
        ('file', '[\"removed\"]', '{}', '2026-01-01T00:00:00.000Z', 3),
        ('vote', '[\"removed\"]', '{}', '2026-01-01T00:00:00.000Z', 0),
        ('file', '[\"waiting\"]', '{}', '2026-01-01T00:00:00.000Z', 0),
        ('vote', '[\"waiting\"]', '{}', '2026-01-01T00:00:00.000Z', 0)",
    )
    .await;
    let bytes = a.db.call(|c| backup_file(c)).await.unwrap();
    let Ok(records) = parse(&bytes) else {
        panic!("the backup can be read");
    };
    let files: Vec<(&str, &str)> = (records.iter())
        .filter(|r| FILE_KINDS.contains(&r.kind.as_str()))
        .map(|r| (r.kind.as_str(), r.key.as_str()))
        .collect();
    let waiting = r#"["waiting"]"#;
    assert_eq!(files, [("file", waiting), ("vote", waiting)]);
}

#[tokio::test]
async fn another_user_at_the_same_address_is_another_folder() {
    let (url, _) = serve().await;
    let a = Device::open(&url, &[]).await;
    let connect = |username: &str| {
        let body = json!({"url": url, "username": username, "password": "fake"}).to_string();
        put_settings(State(a.db.clone()), body.into())
    };
    drop(connect("ann").await.unwrap());
    let applied = "SELECT CAST(count(*) AS TEXT) FROM sync_records WHERE applied = 1";
    a.sql(
        "INSERT INTO sync_records (kind, record_key, data, changed_at, applied) VALUES
        ('vote', '[\"gone\"]', NULL, '2026-01-01T00:00:00.000Z', 1)",
    )
    .await;
    drop(connect("ann").await.unwrap());
    assert_ne!(a.value(applied).await.as_deref(), Some("0"));
    drop(connect("bob").await.unwrap());
    assert_eq!(a.value(applied).await.as_deref(), Some("0"));
}

#[tokio::test]
async fn a_change_of_another_device_arrives_while_the_app_stays_open() {
    let pictures = fixtures();
    let (url, _) = serve().await;
    let a = Device::open(&url, &[("one.png", &pictures.first)]).await;
    let b = Device::open(&url, &[("one.png", &pictures.first)]).await;
    a.sync(Trigger::Full).await;
    let open = tokio::spawn(watch(b.db.clone()));
    let limit = Duration::from_secs(20);
    let wait_for = |query: &'static str, wanted: &'static str| {
        let b = &b;
        tokio::time::timeout(limit, async move {
            while b.value(query).await.as_deref() != Some(wanted) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    };
    tokio::time::timeout(limit, async {
        while b.db.sync.snapshot()["state"] != "idle" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the sync at start ended");
    a.sql(&vote(7)).await;
    a.sync(Trigger::Change).await;
    // The gap between two reads passed.
    b.db.sync.last_read.store(0, Ordering::Relaxed);
    wait_for("SELECT CAST(score AS TEXT) FROM file_votes", "7")
        .await
        .expect("the vote arrived without a restart or Sync now");
    open.abort();
}

#[tokio::test]
async fn a_check_of_an_unchanged_folder_uploads_nothing_and_keeps_local_changes_due() {
    let pictures = fixtures();
    let (url, store) = serve().await;
    let a = Device::open(&url, &[("one.png", &pictures.first)]).await;
    a.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;
    let before = store.files()["/dav/GoonCave/library.json.gz"].1;
    a.sql(&vote(3)).await;
    a.sync(Trigger::Check).await;
    assert_eq!(store.files()["/dav/GoonCave/library.json.gz"].1, before);
    assert!(a.db.sync.changed.load(Ordering::Relaxed));
    a.sync(Trigger::Change).await;
    assert_eq!(store.files()["/dav/GoonCave/library.json.gz"].1, before);
    assert_eq!(store.named(CHANGES).len(), 1);
}

const SCORE: &str = "SELECT CAST(score AS TEXT) FROM file_votes";

/// Two devices that have merged the same folder, the first one's vote included.
async fn in_step() -> (String, Dav, Device, Device) {
    let pictures = fixtures();
    let (url, dav) = serve().await;
    let a = Device::open(&url, &[("a.png", &pictures.first)]).await;
    let b = Device::open(&url, &[("b.png", &pictures.first)]).await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    a.sync(Trigger::Full).await;
    a.sql(&vote(1)).await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Check).await;
    assert_eq!(b.value(SCORE).await.as_deref(), Some("1"));
    dav.take_sent();
    (url, dav, a, b)
}

/// Makes the changes in the folder look decades old to it and to `devices`.
async fn age_changes(dav: &Dav, devices: [&Device; 2]) {
    let mut files = dav.0.lock().unwrap().clone();
    for name in dav.named("changes-1") {
        let file = files.remove(&format!("/dav/GoonCave/{name}")).unwrap();
        let old = name.replace("changes-1", "changes-0");
        files.insert(format!("/dav/GoonCave/{old}"), file);
    }
    *dav.0.lock().unwrap() = files;
    for device in devices {
        device
            .sql("UPDATE sync_folder_state SET files = replace(files, 'changes-1', 'changes-0')")
            .await;
    }
}

#[tokio::test]
async fn a_change_travels_alone_and_the_full_file_is_not_read_again() {
    let (_, dav, a, b) = in_step().await;
    let full = dav.files()["/dav/GoonCave/library.json.gz"].clone();
    a.sql(&vote(-1)).await;
    a.sync(Trigger::Change).await;
    // A start reads the folder too, and knows what it had from the database.
    b.sync(Trigger::Full).await;
    assert_eq!(b.value(SCORE).await.as_deref(), Some("-1"));
    let sent = dav.take_sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains(CHANGES), "{sent:?}");
    assert!(dav.files()["/dav/GoonCave/library.json.gz"] == full);
}

#[tokio::test]
async fn old_changes_fold_into_the_full_file_and_devices_in_step_do_not_download_it() {
    let (url, dav, a, b) = in_step().await;
    age_changes(&dav, [&a, &b]).await;
    let full = dav.files()["/dav/GoonCave/library.json.gz"].1;

    // Closing the app leaves no time for the full file.
    a.sql(&vote(-1)).await;
    a.sync(Trigger::Leave).await;
    assert_eq!(dav.files()["/dav/GoonCave/library.json.gz"].1, full);
    b.sync(Trigger::Check).await;
    assert_ne!(dav.files()["/dav/GoonCave/library.json.gz"].1, full);
    assert_eq!(dav.named(CHANGES), Vec::<String>::new());
    dav.take_sent();

    a.sync(Trigger::Full).await;
    a.sync(Trigger::Check).await;
    let sent = dav.take_sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains(FOLDED), "{sent:?}");

    let c = Device::open(&url, &[("c.png", &fixtures().first)]).await;
    c.sync(Trigger::Full).await;
    assert_eq!(c.value(SCORE).await.as_deref(), Some("-1"));
}

#[tokio::test]
async fn a_device_that_missed_a_change_before_it_was_folded_reads_the_full_file() {
    let (_, dav, a, b) = in_step().await;
    a.sql(&vote(-1)).await;
    a.sync(Trigger::Change).await;
    age_changes(&dav, [&a, &b]).await;
    a.sync(Trigger::Full).await;
    assert_eq!(dav.named(CHANGES), Vec::<String>::new());
    b.sync(Trigger::Check).await;
    assert_eq!(b.value(SCORE).await.as_deref(), Some("-1"));
}

#[tokio::test]
async fn an_older_app_that_writes_the_full_file_loses_no_change() {
    let (url, dav, a, _b) = in_step().await;
    // It read the full file before the vote, knows no other file, and writes its own library.
    // The changes beside it are gone, as after a fold on a server that lost its answer.
    {
        let mut files = dav.0.lock().unwrap();
        files.get_mut("/dav/GoonCave/library.json.gz").unwrap().1 = 900;
        files.retain(|path, _| !path.contains(CHANGES));
    }
    a.sync(Trigger::Check).await;
    let c = Device::open(&url, &[("c.png", &fixtures().first)]).await;
    c.sync(Trigger::Full).await;
    assert_eq!(c.value(SCORE).await.as_deref(), Some("1"));
}

#[tokio::test]
async fn damaged_changes_do_not_stop_the_sync() {
    let (_, dav, a, b) = in_step().await;
    dav.0.lock().unwrap().insert(
        "/dav/GoonCave/changes-1700000000000-half.json.gz".into(),
        (vec![31, 139, 8], 901),
    );
    a.sql(&vote(-1)).await;
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Full).await;
    assert_eq!(b.db.sync.snapshot()["state"], "idle");
    assert_eq!(b.value(SCORE).await.as_deref(), Some("-1"));
    // It was old, so it left the folder with the fold.
    assert_eq!(dav.named(CHANGES), Vec::<String>::new());
}

#[tokio::test]
async fn a_fold_never_replaces_what_another_device_wrote_meanwhile() {
    let (_, dav, a, b) = in_step().await;
    age_changes(&dav, [&a, &b]).await;
    dav.1.lock().unwrap().write_after_next_put = true;
    a.sync(Trigger::Full).await;
    assert_eq!(a.db.sync.snapshot()["state"], "idle");
    // The other device left a file nobody can read; the folder was read again and repaired.
    assert_ne!(
        dav.files()["/dav/GoonCave/library.json.gz"].0,
        b"another device"
    );
    b.sync(Trigger::Full).await;
    assert_eq!(b.db.sync.snapshot()["state"], "idle");
    assert_eq!(b.value(SCORE).await.as_deref(), Some("1"));
}

#[tokio::test]
async fn a_damaged_note_about_a_fold_does_not_stop_the_sync() {
    let (_, dav, a, b) = in_step().await;
    dav.0.lock().unwrap().insert(
        "/dav/GoonCave/folded-9000000000000-half.json.gz".into(),
        (vec![31, 139, 8], 901),
    );
    a.sql(&vote(-1)).await;
    a.sync(Trigger::Change).await;
    b.sync(Trigger::Check).await;
    assert_eq!(b.value(SCORE).await.as_deref(), Some("-1"));
}

#[tokio::test]
async fn a_change_that_could_not_be_sent_waits_for_the_next_start() {
    let (_, dav, a, b) = in_step().await;
    a.sql(&vote(-1)).await;
    dav.1.lock().unwrap().cut_next_put = true;
    assert!(run(&a.db, Trigger::Change).await.is_err());
    // As after a restart: nothing in memory says a change is due.
    a.db.sync.take_dirty();
    a.db.sync.pending_upload.store(false, Ordering::Relaxed);
    a.sync(Trigger::Full).await;
    b.sync(Trigger::Check).await;
    assert_eq!(b.value(SCORE).await.as_deref(), Some("-1"));
}

#[tokio::test]
async fn very_many_changes_travel_as_a_full_file() {
    let (_, dav, a, _b) = in_step().await;
    let full = dav.files()["/dav/GoonCave/library.json.gz"].1;
    a.sql(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < {MAX_CHANGED})
         INSERT INTO sync_unsent SELECT 'alias', json_array('t' || i) FROM n"
    ))
    .await;
    a.sync(Trigger::Full).await;
    assert_ne!(dav.files()["/dav/GoonCave/library.json.gz"].1, full);
    assert_eq!(dav.named(CHANGES), Vec::<String>::new());
    assert_eq!(
        a.value("SELECT CAST(count(*) AS TEXT) FROM sync_unsent")
            .await
            .as_deref(),
        Some("0")
    );
}

#[test]
fn changes_are_folded_by_number_size_or_age() {
    let state = |count: usize, size: u64, age: Duration| FolderState {
        etag: None,
        files: (0..count)
            .map(|n| {
                let at = millis() - age.as_millis() as u64;
                (format!("{CHANGES}{at:013}-{n}.json.gz"), size)
            })
            .collect(),
    };
    let hour = Duration::from_secs(60 * 60);
    assert!(!state(0, 0, hour).fold_due());
    assert!(!state(199, 1000, hour).fold_due());
    assert!(state(200, 1000, hour).fold_due());
    assert!(!state(4, 1 << 20, hour).fold_due());
    assert!(state(5, 1 << 20, hour).fold_due());
    assert!(!state(1, 1000, 23 * hour).fold_due());
    assert!(state(1, 1000, 24 * hour).fold_due());
}

#[test]
fn the_folder_is_read_less_often_on_a_metered_network() {
    let job = Job::default();
    let ago = |gap: Duration| millis() - gap.as_millis() as u64;
    job.last_read.store(ago(CHANGE_GAP), Ordering::Relaxed);
    assert!(job.read_due(true));
    assert!(!job.read_due(false));
    job.last_read.store(ago(METERED_GAP), Ordering::Relaxed);
    assert!(job.read_due(false));
    job.last_read.store(millis(), Ordering::Relaxed);
    assert!(!job.read_due(true));
    // The clock was set back a day.
    let day = Duration::from_secs(24 * 60 * 60).as_millis() as u64;
    job.last_read.store(millis() + day, Ordering::Relaxed);
    assert!(job.read_due(true));
}
