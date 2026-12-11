use super::*;
#[test]
fn signed_media_links_preserve_video_extension_and_bind_site_and_address() {
    let key = b"fake-test-key";
    let value = signed(
        key,
        "site-a",
        &json!("https://cdn.example.com/movie.webm?version=2"),
    );
    let path = value.as_str().unwrap();
    assert!(path.starts_with("/explore/media/file.webm?"));
    let url = Url::parse(&format!("http://localhost{path}")).unwrap();
    let q: HashMap<_, _> = url.query_pairs().collect();
    let signature = signature(key, "site-a", &q["u"]);
    assert_eq!(
        q["s"],
        signature
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    assert!(hmac::verify(&key, format!("site-b\0{}", q["u"]).as_bytes(), &signature).is_err());
    assert!(hmac::verify(&key, b"site-a\0https://example.com/other", &signature).is_err());
}
#[test]
fn furaffinity_and_gelbooru_html_keep_categories_and_reject_challenges() {
    let site = Site {
        id: "test".into(),
        name: "Test".into(),
        engine: "furaffinity".into(),
        base: "https://www.furaffinity.net".into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let html="<img id='submissionImg' data-fullview-src='//d.furaffinity.net/file.gif?x=1&amp;y=2' data-tags='u_test_artist test_artist s_canine s_all c_digital'><div class='submission-title'><h2>Neutral &amp; Title</h2></div><section class='submission-description-text'><p>Hello <strong>world</strong></p></section>";
    let p = fa_submission(&site, "7", html).unwrap();
    assert_eq!(p["title"], "Neutral & Title");
    assert_eq!(p["fileUrl"], "https://d.furaffinity.net/file.gif?x=1&y=2");
    let tags = p["tags"].as_array().unwrap();
    assert_eq!(tags.iter().filter(|t| t["tag"] == "test_artist").count(), 1);
    assert_eq!(
        tags.iter().find(|t| t["tag"] == "test_artist").unwrap()["category"],
        "artist"
    );
    assert!(fa_listing(
        &site,
        "<main id='pageid-browse'>Just a moment cf-chl-</main>"
    )
    .is_err());
    assert!(fa_submission(
        &site,
        "7",
        "<img id='submissionImg' src='https://evil.example/file.png'>"
    )
    .is_err());
    let tags=gel_tags("<li class='tag-type-artist'><a href='/index.php?page=wiki&amp;s=view&amp;search=test_artist'>Wiki</a></li><li class='tag-type-metadata'><a href='/index.php?search=digital'>Wiki</a></li>").unwrap();
    assert_eq!(
        tags,
        json!([{"tag":"test_artist","category":"artist"},{"tag":"digital","category":"meta"}])
    );
}
#[test]
fn a_site_that_answers_with_more_posts_than_asked_loses_none() {
    let ids = ["fa".to_owned(), "e621".to_owned()];
    let by_site = HashMap::from([
        (
            "fa".to_owned(),
            vec![json!("fa1"), json!("fa2"), json!("fa3")],
        ),
        ("e621".to_owned(), vec![json!("e1")]),
    ]);
    assert_eq!(
        alternate(&ids, &by_site),
        [json!("fa1"), json!("e1"), json!("fa2"), json!("fa3")]
    );
}

#[tokio::test]
async fn remote_motion_preview_encodes_a_gif_and_rejects_other_media() {
    let temp = tempfile::tempdir().unwrap();
    let temp = temp.path().join("temp");
    let gif = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=15:duration=1",
            "-f",
            "gif",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(gif.status.success());
    let (mime, bytes) = motion_preview(axum::http::Response::new(gif.stdout).into(), &temp)
        .await
        .unwrap();
    assert_eq!(mime, "video/webm");
    assert_eq!(&bytes[..4], &[0x1a, 0x45, 0xdf, 0xa3]);
    assert!(
        motion_preview(axum::http::Response::new("not a GIF").into(), &temp)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_kept_picture_stays_in_the_webview_like_a_streamed_one() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let fetched = kept(&db, "media:site-a:x", "image/png".into(), b"png".to_vec());
    let reread = picture("image/png".into(), b"png".to_vec().into());
    for response in [fetched, reread] {
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            SIGNED_MEDIA_CACHE
        );
    }
    // The picture is kept in the background; the folder must outlive that write.
    for _ in 0..100 {
        if cache::get(&db, "media:site-a:x").await.unwrap().is_some() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the picture was not kept");
}

#[tokio::test]
async fn read_marks_are_batched_and_proxy_key_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let library = dir.path().join("library");
    let db = Database::open(&data, &library).unwrap();
    db.call(|c|{c.execute("INSERT INTO read_marks (scope,item_key,user_id,read_at) VALUES ('post','site-a:7','device-owner','now')",[])?;Ok(())}).await.unwrap();
    let key = media_key(&db).await.unwrap();
    let site = Site {
        id: "site-a".into(),
        name: "Test".into(),
        engine: "e621".into(),
        base: "https://e621.net".into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let p = json!({"remoteId":"7","previewUrl":"https://cdn.example.com/a.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/a.webm","fileExt":"webm","favorited":null});
    let gif = json!({"remoteId":"9","previewUrl":"https://cdn.example.com/poster.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/loop.gif","fileExt":"gif"});
    let decorated = decorate(&db, &site, vec![p.clone(), gif], &key)
        .await
        .unwrap();
    let link = decorated[1]["motionThumbnailUrl"].as_str().unwrap();
    assert!(link.ends_with("&motion=1"));
    assert_eq!(
        verified_media(&key, link),
        Some(("site-a".into(), "https://cdn.example.com/loop.gif".into()))
    );
    assert_eq!(decorated[0]["read"], true);
    assert_eq!(decorated[0]["favoriteDeclined"], false);
    db.call(|c| crate::favorites::decline(c, "site-a", "7", true))
        .await
        .unwrap();
    let declined = decorate(&db, &site, vec![p], &key).await.unwrap();
    assert_eq!(declined[0]["favoriteDeclined"], true);
    // Previews go through the core, which keeps them; the video file streams from the CDN.
    assert_eq!(decorated[0]["fileUrl"], "https://cdn.example.com/a.webm");
    assert_eq!(
        verified_media(&key, decorated[0]["previewUrl"].as_str().unwrap()),
        Some(("site-a".into(), "https://cdn.example.com/a.jpg".into()))
    );
    assert!(decorated[0]["matchPreviewUrl"]
        .as_str()
        .unwrap()
        .starts_with("/explore/media/"));
    let furaffinity = Site {
        engine: "furaffinity".into(),
        ..site
    };
    let p = json!({"remoteId":"8","previewUrl":"https://cdn.example.com/b.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/b.png","fileExt":"png","favorited":null});
    let decorated = decorate(&db, &furaffinity, vec![p], &key).await.unwrap();
    assert!(decorated[0]["previewUrl"]
        .as_str()
        .unwrap()
        .starts_with("/explore/media/"));
    drop(db);
    let db = Database::open(&data, &library).unwrap();
    assert_eq!(media_key(&db).await.unwrap(), key);
}
#[tokio::test]
async fn a_post_from_a_site_without_categories_takes_the_vocabulary_categories() {
    // Rule34 sends every tag as general; Subscriptions, Explore and History all show posts
    // through `decorate`, so an artist the vocabulary knows is an artist on each of them.
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute("INSERT INTO tag_categories (tag,category) VALUES ('known_artist','artist'),('fox','species')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let key = media_key(&db).await.unwrap();
    let site = Site {
        id: "rule34".into(),
        name: "Rule34".into(),
        engine: "gelbooru".into(),
        base: "https://api.rule34.xxx".into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let post = json!({"remoteId":"1","previewUrl":"https://cdn.example.com/a.jpg","sampleUrl":null,"fileUrl":"https://cdn.example.com/a.png","fileExt":"png","favorited":null,
            "tags":[{"tag":"known_artist","category":"general"},{"tag":"Fox","category":"general"},{"tag":"unknown_tag","category":"general"},{"tag":"comic","category":"meta"}]});
    let decorated = decorate(&db, &site, vec![post], &key).await.unwrap();
    assert_eq!(
        decorated[0]["tags"],
        json!([{"tag":"known_artist","category":"artist"},{"tag":"Fox","category":"species"},{"tag":"unknown_tag","category":"general"},{"tag":"comic","category":"meta"}])
    );
}
#[test]
fn a_post_with_a_parent_and_children_finds_both_generations() {
    assert_eq!(
        group_searches("e621", "5", "4", true),
        vec![vec!["~id:4", "~parent:4", "~parent:5"]]
    );
    assert_eq!(
        group_searches("e621", "5", "4", false),
        vec![vec!["~id:4", "~parent:4"]]
    );
    assert_eq!(
        group_searches("danbooru", "5", "4", true),
        vec![vec!["parent:4"], vec!["parent:5"]]
    );
}
#[test]
fn pool_order_accepts_sparse_ids_and_rejects_invented_positions() {
    let p = pool(&json!({"id":3,"name":"neutral_set","post_ids":[7,3,12]})).unwrap();
    assert_eq!(p.ids, vec!["7", "3", "12"]);
    assert!(pool(&json!({"id":3,"name":"set","post_ids":["../secret"]})).is_err());
}

#[tokio::test]
async fn a_kept_group_shows_favorites_made_and_removed_here_since() {
    use crate::library::NOW;
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let site = Site {
        id: "site-a".into(),
        name: "Test".into(),
        engine: "e621".into(),
        base: "https://e621.net".into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    // The site's answer, kept from before either choice: nothing favorited but post 3.
    let kept = json!([
        {"remoteId":"1","previewUrl":"https://cdn.example.com/1.jpg","fileUrl":"https://cdn.example.com/1.jpg","favorited":false},
        {"remoteId":"2","previewUrl":"https://cdn.example.com/2.jpg","fileUrl":"https://cdn.example.com/2.jpg","favorited":false},
        {"remoteId":"3","previewUrl":"https://cdn.example.com/3.jpg","fileUrl":"https://cdn.example.com/3.jpg","favorited":true}
    ]);
    cache::put(
        &db,
        "relations:site-a:2:1:false",
        "relations",
        "application/json",
        kept.to_string().as_bytes(),
    )
    .await
    .unwrap();
    let provider = crate::booru_favorites::provider(&site);
    db.call(move |c| {
        c.execute_batch(&format!("
            INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
              VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
            INSERT INTO active_library_folders (id) VALUES ('d');
            INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
              VALUES ('saved', 'd', '/library/1.jpg', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
            INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at)
              VALUES ('{OWNER_ID}', '{provider}', '1', '/library/1.jpg', 'https://e621.net/posts/1', {NOW}, {NOW});"))?;
        crate::favorites::decline(c, "site-a", "3", true)
    })
    .await
    .unwrap();
    let posts = group(
        &db,
        &Transport::default(),
        &site,
        "2",
        Some("1".into()),
        false,
    )
    .await
    .unwrap();
    let favorited: Vec<_> = posts.iter().map(|p| p["favorited"].clone()).collect();
    assert_eq!(favorited, [json!(true), json!(false), json!(false)]);
}
