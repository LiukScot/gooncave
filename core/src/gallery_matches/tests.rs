use super::*;
use crate::{
    db::write_setting,
    library::{self, NOW},
};
use axum::{response::IntoResponse, routing::get, Router};
use std::process::Command;

fn picture(path: &Path, source: &str) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", source])
        .args(["-frames:v", "1", "-y"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn post(key: &str, link: &str) -> Post {
    Post {
        key: key.into(),
        match_preview_url: link.into(),
        width: Some(160),
        height: Some(120),
        file_ext: Some("png".into()),
        uploader: None,
    }
}

#[test]
fn a_smaller_recompressed_copy_stays_a_candidate() {
    let remote = Remote {
        key: "rule34:1".into(),
        width: 400,
        height: 300,
        // Four bits apart, as a third-size JPEG copy of a library picture measured.
        hash: "f0f0f0f0f0f0f0f0".into(),
        signature: None,
    };
    let local = Fingerprint {
        id: "file".into(),
        folder: "/library".into(),
        path: "a.png".into(),
        thumb: None,
        phash: "f0f0f0f0f0f0f0ff".into(),
        width: 1200,
        height: 900,
    };
    assert!(plausible(&remote, &local));
    let other = Fingerprint {
        phash: "0f0f0f0f0f0f0f0f".into(),
        ..local
    };
    assert!(
        !plausible(&remote, &other),
        "a different picture is no candidate"
    );
}

#[tokio::test]
async fn marks_posts_whose_picture_is_a_favorite_and_ignores_unsigned_links() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let root = db.library().root.clone();
    picture(&root.join("favorite.png"), "testsrc=s=160x120");
    picture(&root.join("not-favorite.png"), "smptebars=s=160x120");
    library::scan(&db).await.unwrap();

    // The site serves the favorite, the library file that is not a favorite, and a picture
    // missing from the library, all at the same size.
    let remote = dir.path().join("remote");
    std::fs::create_dir(&remote).unwrap();
    picture(&remote.join("same.png"), "testsrc=s=160x120");
    picture(&remote.join("smpte.png"), "smptebars=s=160x120");
    picture(&remote.join("other.png"), "mandelbrot=s=160x120");
    let served = remote.clone();
    let app = Router::new().route(
        "/{name}",
        get(
            move |axum::extract::Path(name): axum::extract::Path<String>| {
                let bytes = std::fs::read(served.join(name)).unwrap();
                async move { ([(header::CONTENT_TYPE, "image/png")], bytes).into_response() }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (favorite, seeded) = (root.join("favorite.png"), base.clone());
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,0,1,0,{NOW},{NOW})"), rusqlite::params![OWNER_ID, seeded])?;
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','1',?2,{NOW},{NOW})"), rusqlite::params![OWNER_ID, favorite.to_string_lossy()])?;
            Ok(())
        })
        .await
        .unwrap();
    let key = explore::media_key(&db).await.unwrap();
    let link = |name: &str| {
        explore::signed(&key, "fixture", &json!(format!("{base}/{name}")))
            .as_str()
            .unwrap()
            .to_owned()
    };
    let same = link("same.png");
    let unsigned = same.replace(&same[same.len() - 64..], &"0".repeat(64));
    // A real signature with another address: the signature covers the address.
    let forged = link("other.png").replace("other.png", "same.png");
    let posts = || {
        vec![
            post("fixture:1", &same),
            post("fixture:2", &link("smpte.png")),
            post("fixture:3", &link("other.png")),
            post("fixture:4", &unsigned),
            post("fixture:5", &forged),
            post("fixture:6", &format!("{base}/same.png")),
        ]
    };
    let t = Transport {
        allow_loopback: true,
    };

    assert!(
        matching_keys(&db, &t, posts()).await.unwrap().is_empty(),
        "the policy is off"
    );
    db.call(|c| {
        write_setting(
            c,
            "duplicates.policy",
            &json!({"enabled": true, "style": "favorite_all", "preferredProviders": []}),
        )
    })
    .await
    .unwrap();
    assert_eq!(
        matching_keys(&db, &t, posts()).await.unwrap(),
        ["fixture:1"]
    );
    server.abort();
    let _ = server.await;
    assert_eq!(
        matching_keys(&db, &t, posts()).await.unwrap(),
        ["fixture:1"],
        "a post compared before is not downloaded again"
    );

    let too_many = json!({"posts": (0..=MAX_POSTS).map(|i| json!({"key": format!("k{i}"), "matchPreviewUrl": same, "width": 1, "height": 1, "fileExt": null})).collect::<Vec<_>>()});
    let refused = route(State(db.clone()), Bytes::from(too_many.to_string())).await;
    assert!(matches!(refused, Err(Error::Invalid(_))));
}

#[tokio::test]
async fn only_a_post_of_the_same_shape_and_another_look_contradicts_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let local = dir.path().join("local.png");
    picture(&local, "testsrc=s=160x120");
    let remote = dir.path().join("remote");
    std::fs::create_dir(&remote).unwrap();
    picture(&remote.join("same.png"), "testsrc=s=160x120");
    picture(&remote.join("smpte.png"), "smptebars=s=160x120");
    picture(&remote.join("square.png"), "testsrc=s=120x120");
    let served = remote.clone();
    let app = Router::new().route(
        "/{name}",
        get(
            move |axum::extract::Path(name): axum::extract::Path<String>| {
                let found = std::fs::read(served.join(name));
                async move {
                    match found {
                        Ok(bytes) => ([(header::CONTENT_TYPE, "image/png")], bytes).into_response(),
                        Err(_) => axum::http::StatusCode::NOT_FOUND.into_response(),
                    }
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let seeded = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,0,1,0,{NOW},{NOW})"), rusqlite::params![OWNER_ID, seeded])?;
            Ok(())
        })
        .await
        .unwrap();
    let site = boorus::site(&db, "fixture".into()).await.unwrap().unwrap();
    let t = Transport {
        allow_loopback: true,
    };
    // The site's own file is larger than the library copy, at the same shape.
    let post = |width: i64, preview: &str| json!({"width": width, "height": 240, "fileExt": "png", "previewUrl": format!("{base}/{preview}")});
    let contradicts = |post: Value, local: &'static str| {
        let (t, site, local) = (&t, &site, dir.path().join(local));
        async move { post_contradicts_file(t, site, &post, &local, "IMAGE", Some((160, 120))).await }
    };
    assert!(!contradicts(post(320, "same.png"), "local.png")
        .await
        .unwrap());
    assert!(
        contradicts(post(320, "smpte.png"), "local.png")
            .await
            .unwrap(),
        "the same shape with another look is another picture"
    );
    assert!(
        !contradicts(post(240, "smpte.png"), "local.png")
            .await
            .unwrap(),
        "another shape is another crop of the picture, whose tags apply"
    );
    let mut no_size = post(320, "same.png");
    no_size["width"] = Value::Null;
    assert!(
        !contradicts(no_size, "local.png").await.unwrap(),
        "a picture of unknown size is compared by its look"
    );
    let mut other_look = post(320, "smpte.png");
    other_look["width"] = Value::Null;
    assert!(contradicts(other_look, "local.png").await.unwrap());
    let mut cropped = post(320, "square.png");
    cropped["width"] = Value::Null;
    assert!(
        !contradicts(cropped, "local.png").await.unwrap(),
        "a preview of another shape is another crop"
    );
    assert!(
        contradicts(post(320, "missing.png"), "local.png")
            .await
            .is_err(),
        "an unreachable preview can be checked again"
    );
    let video = post(320, "missing.png");
    let video = post_contradicts_file(&t, &site, &video, &local, "VIDEO", Some((160, 120)));
    assert!(!video.await.unwrap(), "a video is not compared by look");
    // A GIF saved under a .jpg name, as a site may serve it, is still a picture to compare.
    let gif = dir.path().join("saved-as.gif");
    picture(&gif, "testsrc=s=160x120");
    std::fs::rename(&gif, dir.path().join("library-copy.jpg")).unwrap();
    let mut gif_post = post(320, "smpte.png");
    gif_post["width"] = Value::Null;
    assert!(
        contradicts(gif_post, "library-copy.jpg").await.unwrap(),
        "a GIF picture is compared by its look"
    );
    // A see-through picture is not compared by look, so even another picture passes.
    picture(
        &local,
        "color=c=red@0.0:s=160x120,format=rgba,drawbox=x=40:y=30:w=80:h=60:color=blue:t=fill",
    );
    assert!(!contradicts(post(320, "smpte.png"), "local.png")
        .await
        .unwrap());
    server.abort();
}

#[test]
fn hash_distance_counts_differing_bits_and_rejects_malformed_hashes() {
    assert_eq!(hash_distance("00000000000000ff", "000000000000000f"), 4);
    assert_eq!(hash_distance("0000", "0000"), u32::MAX);
    assert_eq!(
        hash_distance("+00000000000000f", "000000000000000f"),
        u32::MAX
    );
}
