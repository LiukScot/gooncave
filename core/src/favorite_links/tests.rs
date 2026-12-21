use super::*;
use crate::library::{self, NOW};
use axum::{extract::Request, http::header, response::IntoResponse, routing::any, Router};
use std::{path::Path, process::Command};

fn picture(path: &Path, source: &str) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", source])
        .args(["-frames:v", "1", "-y"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[tokio::test]
async fn a_link_to_an_edit_of_the_files_picture_is_dropped_and_the_real_one_stays() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let root = db.library().root.clone();
    let original = "testsrc=s=160x120";
    let edit = "testsrc=s=160x120,drawbox=x=40:y=30:w=60:h=50:color=white:t=fill";
    picture(&root.join("a.png"), original);
    picture(&root.join("b.png"), "smptebars=s=160x120");
    library::scan(&db).await.unwrap();

    let remote = dir.path().join("remote");
    std::fs::create_dir(&remote).unwrap();
    picture(&remote.join("original.png"), original);
    picture(&remote.join("edit.png"), edit);
    picture(&remote.join("bars.png"), "mandelbrot=s=160x120");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = remote.clone();
    let app = Router::new().fallback(any(move |request: Request| {
        let folder = served.clone();
        async move {
            let bytes =
                std::fs::read(folder.join(request.uri().path().trim_start_matches('/'))).unwrap();
            ([(header::CONTENT_TYPE, "image/png")], bytes).into_response()
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (a, b) = (root.join("a.png"), root.join("b.png"));
    db.call(move |c| {
            for (id, path) in [("1", &a), ("2", &a), ("3", &b), ("4", &b), ("5", &a)] {
                c.execute(
                    &format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture',?2,?3,{NOW},{NOW})"),
                    params![OWNER_ID, id, path.to_string_lossy()],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let sites = vec![Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    }];
    let mut links = load_links(&db).await.unwrap();
    for link in &mut links {
        let image = ["original", "edit", "bars", "bars", "edit"]
            [link.remote_id.parse::<usize>().unwrap() - 1];
        let (width, height) = if link.remote_id == "5" {
            (80.0, 60.0)
        } else {
            (160.0, 120.0)
        };
        link.post = Some(
            json!({"previewUrl": format!("{}/{image}.png", sites[0].base), "width": width, "height": height, "fileExt": "png"}),
        );
    }
    let transport = Transport {
        allow_loopback: true,
    };
    let mut total = Report::default();
    for group in groups(links) {
        total.add(judge(&db, &sites, &transport, group).await.unwrap());
    }
    let report = total.json();
    let left: Vec<String> = db
        .call(|c| {
            let mut s = c.prepare("SELECT remote_id FROM favorite_items ORDER BY remote_id")?;
            let ids = s
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(ids)
        })
        .await
        .unwrap();
    server.abort();
    assert_eq!(
        report["removed"],
        json!([{"provider": "fixture", "remoteId": "2"}])
    );
    assert_eq!(
        left,
        ["1", "3", "4", "5"],
        "a file no linked post matches keeps every link, and a post of another size is not judged"
    );
    assert_eq!(report["unresolvedFiles"], 1);
}

#[test]
fn progress_polls_do_not_count_as_the_person_using_the_app() {
    assert!(polled("/api/v1/favorites/recheck"));
    assert!(polled("/api/v1/tagging"));
    assert!(polled("/api/v1/best-quality/status"));
    assert!(!polled("/api/v1/files"));
    assert!(!polled("/api/v1/favorites"));
}

#[tokio::test]
async fn a_large_library_is_checked_whole() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    picture(&db.library().root.join("a.png"), "testsrc=s=160x120");
    library::scan(&db).await.unwrap();
    db.call(|c| {
        c.execute(
            &format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5001)
                 INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at)
                 SELECT ?1, 'fixture', n.i, files.path, {NOW}, {NOW} FROM n, files"
            ),
            [OWNER_ID],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(load_links(&db).await.unwrap().len(), 5001);
}

#[tokio::test]
async fn a_site_that_is_turned_off_is_not_asked() {
    let asked = std::sync::Arc::new(AtomicBool::new(false));
    let seen = asked.clone();
    let app = Router::new().fallback(any(move || {
        seen.store(true, Ordering::Relaxed);
        async { "{}" }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut sites = vec![Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: false,
        public: Value::Null,
    }];
    let link = Link {
        provider: "fixture".into(),
        remote_id: "1".into(),
        file_path: String::new(),
        file: Fingerprint {
            id: String::new(),
            folder: String::new(),
            path: String::new(),
            thumb: None,
            phash: String::new(),
            width: 1,
            height: 1,
        },
        post: None,
        gone: false,
    };
    let transport = Transport {
        allow_loopback: true,
    };
    assert!(matches!(
        fetch_post(&transport, &sites, &link).await,
        Fetched::Unread
    ));
    assert!(
        matches!(
            verdict(&transport, &sites, &link, &[]).await,
            Verdict::Skipped
        ),
        "no retry can judge the link, so it does not hold its file back"
    );
    assert!(!asked.load(Ordering::Relaxed));
    sites[0].enabled = true;
    fetch_post(&transport, &sites, &link).await;
    assert!(
        asked.load(Ordering::Relaxed),
        "the site is asked when it is on"
    );
    server.abort();
}
