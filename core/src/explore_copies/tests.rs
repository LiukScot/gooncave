use super::*;
use crate::{db::OWNER_ID, library::NOW};
use axum::{http::header, response::IntoResponse, routing::get, Router};
use std::{path::Path, process::Command};

fn picture(path: &Path, source: &str, extra: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", source])
        .args(extra)
        .args(["-frames:v", "1", "-y"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn two_posts_of_one_uploader_on_one_site_are_not_compared() {
    let post = |key: &str, site: &str, uploader: Option<&str>, width: i64| Candidate {
        key: key.into(),
        site: site.into(),
        raw: String::new(),
        uploader: uploader.map(str::to_owned),
        width,
        height: 400,
        file_ext: None,
    };
    let original = post("a:1", "a", Some("Artist"), 600);
    assert!(!comparable(
        &original,
        &post("a:2", "a", Some("artist"), 600)
    ));
    assert!(!comparable(&original, &post("a:2", "a", None, 600)));
    assert!(comparable(&original, &post("a:2", "a", Some("other"), 600)));
    assert!(comparable(
        &original,
        &post("b:1", "b", Some("artist"), 300 * 2)
    ));
    assert!(
        !comparable(&original, &post("b:1", "b", None, 400)),
        "another shape is another picture"
    );
}

#[tokio::test]
async fn a_smaller_recompressed_copy_on_another_site_is_found_on_the_page_and_across_pages() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let remote = dir.path().join("remote");
    std::fs::create_dir(&remote).unwrap();
    picture(&remote.join("original.png"), "testsrc=s=640x480", &[]);
    picture(
        &remote.join("copy.jpg"),
        "testsrc=s=640x480",
        &["-vf", "scale=320:240", "-q:v", "6"],
    );
    picture(&remote.join("other.png"), "mandelbrot=s=640x480", &[]);
    let served = remote.clone();
    let app = Router::new().route(
        "/{name}",
        get(
            move |axum::extract::Path(name): axum::extract::Path<String>| {
                let mime = if name.ends_with(".jpg") {
                    "image/jpeg"
                } else {
                    "image/png"
                };
                let found = std::fs::read(served.join(name));
                async move {
                    match found {
                        Ok(bytes) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
                        Err(_) => axum::http::StatusCode::NOT_FOUND.into_response(),
                    }
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // Two sites cannot share an address.
    let seeded = [
        ("first", base.clone()),
        ("second", base.replace("127.0.0.1", "localhost")),
    ];
    db.call(move |c| {
            for (order, (id, address)) in seeded.iter().enumerate() {
                c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at) VALUES (?1,?2,?1,'e621',?3,0,1,?4,{NOW},{NOW})"), rusqlite::params![id, OWNER_ID, address, order as i64])?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let key = explore::media_key(&db).await.unwrap();
    let post = |site: &str, id: &str, name: &str, size: (i64, i64)| Post {
        key: format!("{site}:{id}"),
        match_preview_url: explore::signed(&key, site, &json!(format!("{base}/{name}")))
            .as_str()
            .unwrap()
            .to_owned(),
        width: Some(size.0),
        height: Some(size.1),
        file_ext: name.rsplit('.').next().map(str::to_owned),
        uploader: None,
    };
    let t = Transport {
        allow_loopback: true,
    };
    let budget = Duration::from_secs(30);

    let page = vec![
        post("first", "1", "original.png", (640, 480)),
        post("second", "2", "copy.jpg", (320, 240)),
        post("second", "3", "other.png", (640, 480)),
        post("first", "4", "copy.jpg", (320, 240)),
    ];
    assert_eq!(
        copies(&db, &t, page, Vec::new(), budget).await.unwrap(),
        [["second:2", "first:1"], ["first:4", "second:2"]],
        "a copy on the same site with no uploader named is left alone"
    );

    let later = vec![post("second", "2", "copy.jpg", (320, 240))];
    let shown = vec![
        post("first", "1", "original.png", (640, 480)),
        post("second", "3", "other.png", (640, 480)),
    ];
    // The site is gone: the picture loaded with the earlier page is not downloaded again.
    std::fs::remove_file(remote.join("original.png")).unwrap();
    assert_eq!(
        copies(&db, &t, later, shown, budget).await.unwrap(),
        [["second:2", "first:1"]]
    );

    let unread = vec![
        post("first", "5", "missing.png", (640, 480)),
        post("second", "2", "copy.jpg", (320, 240)),
    ];
    assert!(
        copies(&db, &t, unread, Vec::new(), budget)
            .await
            .unwrap()
            .is_empty(),
        "a picture that cannot be read is in no pair"
    );
    server.abort();
}
