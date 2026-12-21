use super::*;
use axum::{extract::Request, response::IntoResponse, routing::any, Router};
use std::sync::{Arc, Mutex};
#[test]
fn cookie_checks_require_authenticated_actions() {
    assert!(authenticated_page(
        "gelbooru",
        "<a href='index.php?page=account&amp;s=login&amp;code=01'>Log out</a>"
    ));
    assert!(!authenticated_page(
        "gelbooru",
        "<a href='index.php?page=account&amp;s=login'>Log in</a>"
    ));
    // Rule34 logs out through a form since December 2026.
    assert!(authenticated_page(
        "gelbooru",
        "<form method='post' action='index.php?page=account&amp;s=login&amp;code=01'><button>Logout</button></form>"
    ));
    assert!(authenticated_page(
        "furaffinity",
        "<a href='/fav/7/?key=fake'>Favorite</a>"
    ));
    assert!(authenticated_page(
        "furaffinity",
        "<a href='/unfav/7/?key=fake'>Unfavorite</a>"
    ));
    assert!(!authenticated_page(
        "furaffinity",
        "<a href='/login/'>Log in</a>"
    ));
}
struct Fixture {
    base: String,
    requests: Arc<Mutex<Vec<(String, HeaderMap)>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn fixture(body: String, content_type: &'static str) -> Fixture {
    fixture_answers(vec![body], content_type).await
}
/// Answers each request with the next body; the last one answers the rest.
async fn fixture_answers(bodies: Vec<String>, content_type: &'static str) -> Fixture {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    let app = Router::new().fallback(any(move |request: Request| {
        let next = log.lock().unwrap().len().min(bodies.len() - 1);
        let body = bodies[next].clone();
        let log = log.clone();
        async move {
            log.lock()
                .unwrap()
                .push((request.uri().to_string(), request.headers().clone()));
            ([(reqwest::header::CONTENT_TYPE, content_type)], body).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Fixture {
        base,
        requests,
        task,
    }
}
fn site(engine: &str, base: &str) -> Site {
    Site {
        id: "test-site".into(),
        name: "Test site".into(),
        engine: engine.into(),
        base: base.into(),
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: Some("a=fake-session".into()),
        enabled: true,
        public: Value::Null,
    }
}
#[test]
fn calendar_periods_use_inclusive_monday_weeks_and_leap_years() {
    for (window, anchor, start, end) in [
        ("day", "2026-10-13", "2026-10-13", "2026-10-13"),
        ("week", "2026-10-13", "2026-10-12", "2026-10-18"),
        ("month", "2024-02-29", "2024-02-01", "2024-02-29"),
        ("year", "2026-10-13", "2026-01-01", "2026-12-31"),
    ] {
        let s = Search {
            window: window.into(),
            date: date(anchor).unwrap(),
            ..Default::default()
        };
        assert_eq!(period(&s), Some((date(start).unwrap(), date(end).unwrap())));
    }
    assert_eq!(
        date_tag(date("2026-10-13").unwrap(), date("2026-10-13").unwrap()),
        "date:2026-10-13"
    );
    for raw in [
        "2026-02-30",
        "9999-12-31",
        "0000-01-01",
        "2026-1-01",
        "ééééé",
    ] {
        assert!(date(raw).is_err(), "{raw}");
    }
}
#[tokio::test]
async fn moebooru_categories_arrive_with_posts_without_extra_requests() {
    let f = fixture(
        json!({"posts":[{"id":7,"tags":"test_artist test_character plain"}],
            "tags":{"test_artist":"artist","test_character":"character","plain":"general"}})
        .to_string(),
        "application/json",
    )
    .await;
    let posts = search(
        &Transport {
            allow_loopback: true,
        },
        &site("moebooru", &f.base),
        &Search::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        posts[0]["tags"],
        json!([
            {"tag":"test_artist","category":"artist"},{"tag":"test_character","category":"character"},{"tag":"plain","category":"general"}
        ])
    );
    let requests = f.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].0.contains("api_version=2"));
    assert!(requests[0].0.contains("include_tags=1"));
}

#[test]
fn philomena_namespaces_preserve_artist_and_character_groups() {
    assert_eq!(
        json!(tags(
            "philomena",
            &json!({"tags":["artist:test artist","oc:test character","plain"]})
        )
        .unwrap()),
        json!([{"tag":"artist:test_artist","category":"artist"},{"tag":"oc:test_character","category":"character"},{"tag":"plain","category":"general"}])
    );
}

#[tokio::test]
async fn philomena_hot_excludes_old_all_time_high_scores() {
    let f = fixture(json!({"images":[]}).to_string(), "application/json").await;
    search(
        &Transport {
            allow_loopback: true,
        },
        &site("philomena", &f.base),
        &Search {
            sort: "hot".into(),
            tags: vec!["safe".into()],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let requested = f.requests.lock().unwrap()[0].0.clone();
    let url = Url::parse(&format!("http://localhost{requested}")).unwrap();
    let pairs = url
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    let today = OffsetDateTime::now_utc().date();
    assert_eq!(
        pairs["q"],
        format!(
            "(safe) AND created_at.gte:{} AND created_at.lte:{today}",
            today - time::Duration::days(1)
        )
    );
    assert_eq!(pairs["sf"], "wilson_score");
}

#[tokio::test]
async fn detection_does_not_guess_an_engine_from_an_empty_shared_response() {
    let f = fixture("[]".into(), "application/json").await;
    assert!(!probe(
        &Transport {
            allow_loopback: true
        },
        &site("danbooru", &f.base)
    )
    .await
    .unwrap());
}
#[tokio::test]
async fn cookie_check_reads_account_pages_with_the_saved_cookie() {
    let transport = Transport {
        allow_loopback: true,
    };
    for (engine, html, path) in [
        (
            "gelbooru",
            "<a href='index.php?s=login&amp;code=01'>Log out</a>",
            "/index.php?page=account&s=home",
        ),
        ("furaffinity", "<a href='/fav/7/'>Favorite</a>", "/view/7/"),
    ] {
        let f = fixture(html.into(), "text/html").await;
        let site = site(engine, &f.base);
        check_cookie(&transport, &site, &[json!({"remoteId":"7"})])
            .await
            .unwrap();
        let requests = f.requests.lock().unwrap();
        assert_eq!(requests[0].0, path);
        assert_eq!(requests[0].1.get(COOKIE).unwrap(), "a=fake-session");
    }
}
#[tokio::test]
async fn a_gelbooru_search_with_no_results_answers_an_empty_body() {
    let t = Transport {
        allow_loopback: true,
    };
    let f = fixture(String::new(), "application/json").await;
    let posts = search(&t, &site("gelbooru", &f.base), &Search::default())
        .await
        .unwrap();
    assert!(posts.is_empty());
    assert_eq!(f.requests.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn a_gelbooru_post_read_as_xml_carries_its_upload_date_not_its_last_edit() {
    let t = Transport {
        allow_loopback: true,
    };
    // Rule34 puts each field in an attribute, Gelbooru in a child element.
    for xml in [
        r#"<?xml version="1.0" encoding="UTF-8"?><posts count="1" offset="0"><post id="7" file_url="https://cdn.example.com/a.png?x=1&amp;y=2" tags=" plain " change="1780000000" created_at="Tue Nov 17 15:00:51 +0100 2020" owner="anon"/></posts>"#,
        r#"<posts count="1"><post><id>7</id><file_url>https://cdn.example.com/a.png?x=1&amp;y=2</file_url><tags><![CDATA[plain]]></tags><change>1780000000</change><created_at>Tue Nov 17 15:00:51 +0100 2020</created_at><owner>anon</owner></post></posts>"#,
    ] {
        let f = fixture(xml.into(), "text/xml").await;
        let posts = search(&t, &site("gelbooru", &f.base), &Search::default())
            .await
            .unwrap();
        assert_eq!(posts.len(), 1, "{xml}");
        assert_eq!(posts[0]["createdAt"], "2020-11-17T15:00:51+01:00", "{xml}");
        assert_eq!(posts[0]["uploader"], "anon", "{xml}");
        assert_eq!(
            posts[0]["fileUrl"], "https://cdn.example.com/a.png?x=1&y=2",
            "{xml}"
        );
        let query = f.requests.lock().unwrap()[0].0.clone();
        assert!(!query.contains("json=1"), "{query}");
    }
}
#[tokio::test]
async fn a_gelbooru_refusal_says_why_and_broken_lists_are_not_read_as_empty() {
    let f = fixture(
        r#"<response success="false" reason="Missing authentication."/>"#.into(),
        "text/xml",
    )
    .await;
    let error = search(
        &Transport {
            allow_loopback: true,
        },
        &site("gelbooru", &f.base),
        &Search::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), NEEDS_KEY);
    let rule34 = xml_posts(
        r#"<?xml version="1.0"?><error>Missing authentication. Go to api.rule34.xxx</error>"#,
    )
    .unwrap_err();
    assert_eq!(rule34.to_string(), NEEDS_KEY);
    let banned = xml_posts(r#"<response success="false" reason="Banned."/>"#).unwrap_err();
    assert_eq!(banned.to_string(), "The site refused the search: Banned.");
    assert!(xml_posts("<posts><post id='1' broken></posts>").is_err());
    assert!(xml_posts("<html><body>Challenge</body></html>").is_err());
    let many = format!("<posts>{}</posts>", "<post id='1'/>".repeat(101));
    assert!(xml_posts(&many).is_err());
}
#[tokio::test]
async fn all_nine_engines_search_and_preserve_ids_media_and_tag_categories() {
    let cases=[
   ("e621",json!({"posts":[{"id":7,"file":{"url":"https://cdn.example.com/file.webm","width":640,"height":480,"ext":"webm"},"preview":{"url":"https://cdn.example.com/thumb.jpg"},"sample":{"url":"https://cdn.example.com/sample.jpg"},"score":{"total":22},"tags":{"artist":["test_artist"],"species":["canine"]},"pools":[3],"relationships":{"parent_id":4,"has_children":true},"is_favorited":true,"vote":-1}]}).to_string(),"application/json","/posts.json",Some("Basic ZmFrZS11c2VyOmZha2Uta2V5")),
   ("danbooru",json!([{"id":7,"file_url":"https://cdn.example.com/file.png","preview_file_url":"https://cdn.example.com/thumb.jpg","tag_string_general":"plain","tag_string_artist":"test_artist","parent_id":4}]).to_string(),"application/json","/posts.json",Some("Basic ZmFrZS11c2VyOmZha2Uta2V5")),
   ("moebooru",json!([{"id":7,"file_url":"https://cdn.example.com/file.jpg","tags":"plain"}]).to_string(),"application/json","/post.json",None),
   ("gelbooru",json!({"post":[{"id":"7","file_url":"https://cdn.example.com/file.gif","tags":"plain"}]}).to_string(),"application/json","/index.php",None),
   ("sankaku",json!([{"id":"abc-7","file_url":"https://cdn.example.com/file.png","tags":[{"name":"test_artist","type":1}],"created_at":{"s":1720000000}}]).to_string(),"application/json","/posts",Some("Bearer fake-key")),
   ("philomena",json!({"images":[{"id":7,"view_url":"https://cdn.example.com/file.png","tags":["plain"],"representations":{"medium":"https://cdn.example.com/thumb.png"}}]}).to_string(),"application/json","/api/v1/json/search/images",None),
   ("szurubooru",json!({"results":[{"id":7,"contentUrl":"https://cdn.example.com/file.png","tags":[{"names":["test_artist"],"category":"artist"}]}]}).to_string(),"application/json","/api/posts/",Some("Token ZmFrZS11c2VyOmZha2Uta2V5")),
   ("shimmie","<posts count='1'><post id='7' file_url='https://cdn.example.com/file.png?x=1&amp;y=2' tags='plain' width='640'/></posts>".into(),"application/xml","/api/danbooru/find_posts/index.xml",None),
   ("furaffinity","<main id='pageid-browse'><figure id='sid-7' class='r-general'><a href='/view/7/'><img src='//t.furaffinity.net/7.jpg' data-tags='u_test_artist s_canine plain' data-width='640'></a><a href='/user/test_artist/'>Artist</a></figure></main>".into(),"text/html","/browse/",None),
  ];
    let t = Transport {
        allow_loopback: true,
    };
    for (engine, body, mime, path, auth) in cases {
        let f = fixture(body, mime).await;
        let s = site(engine, &f.base);
        let posts = search(&t, &s, &Search::default())
            .await
            .unwrap_or_else(|e| panic!("{engine}: {e}"));
        assert_eq!(posts.len(), 1, "{engine}");
        assert!(!posts[0]["tags"].as_array().unwrap().is_empty(), "{engine}");
        let requests = f.requests.lock().unwrap();
        let (path_requested, h) = &requests[0];
        assert!(
            path_requested.starts_with(path),
            "{engine}: {path_requested}"
        );
        assert_eq!(
            h.get(AUTHORIZATION).map(|h| h.to_str().unwrap()),
            auth,
            "{engine}"
        );
        if engine == "gelbooru" {
            assert!(path_requested.contains("api_key=fake-key"));
            assert!(path_requested.contains("pid=0"));
        }
        if engine == "philomena" {
            assert_eq!(h.get("x-philomena-api-key").unwrap(), "fake-key");
        }
        if engine == "furaffinity" {
            assert_eq!(h.get(COOKIE).unwrap(), "a=fake-session");
        }
        if engine == "e621" {
            assert_eq!(posts[0]["poolIds"], json!(["3"]));
            assert_eq!(posts[0]["parentId"], "4");
            assert_eq!(posts[0]["voted"], -1);
            assert_eq!(posts[0]["fileExt"], "webm");
            assert_eq!(posts[0]["favorited"], true);
        }
        if engine == "shimmie" {
            assert_eq!(
                posts[0]["fileUrl"],
                "https://cdn.example.com/file.png?x=1&y=2"
            );
            assert_eq!(posts[0]["height"], Value::Null);
        }
    }
}
#[tokio::test]
async fn search_period_pagination_and_engine_authentication_are_sent_to_the_remote_api() {
    let t = Transport {
        allow_loopback: true,
    };
    for (engine, body, expected) in [
        (
            "e621",
            json!({"posts":[]}),
            "order:score date:2026-10-12..2026-10-18",
        ),
        (
            "danbooru",
            json!([]),
            "order:score date:2026-10-12..2026-10-18",
        ),
        (
            "moebooru",
            json!([]),
            "order:score date:2026-10-12..2026-10-18",
        ),
        (
            "sankaku",
            json!([]),
            "order:popular date:2026-10-12..2026-10-18",
        ),
        (
            "szurubooru",
            json!({"results":[]}),
            "sort:score creation-time:2026-10-12..2026-10-18",
        ),
        (
            "philomena",
            json!({"images":[]}),
            "(canine) AND created_at.gte:2026-10-12 AND created_at.lte:2026-10-18",
        ),
    ] {
        let f = fixture(body.to_string(), "application/json").await;
        let s = Search {
            tags: vec!["canine".into()],
            sort: "popular".into(),
            window: "week".into(),
            date: date("2026-10-13").unwrap(),
            page: 3,
            limit: 20,
            before: None,
        };
        search(&t, &site(engine, &f.base), &s).await.unwrap();
        let logs = f.requests.lock().unwrap();
        let u = Url::parse(&format!("{}{}", f.base, logs[0].0)).unwrap();
        let q: std::collections::HashMap<_, _> = u.query_pairs().collect();
        let key = if engine == "philomena" {
            "q"
        } else if engine == "szurubooru" {
            "query"
        } else {
            "tags"
        };
        assert!(q[key].contains(expected), "{engine}: {:?}", q);
        if engine == "szurubooru" {
            assert_eq!(q["offset"], "40");
        } else {
            assert_eq!(q["page"], "3");
        }
    }
}
#[tokio::test]
async fn hot_asks_each_engine_for_its_own_sort_and_recent_posts() {
    let t = Transport {
        allow_loopback: true,
    };
    let today = OffsetDateTime::now_utc().date();
    let yesterday = today - time::Duration::days(1);
    for (engine, body, expected) in [
        ("e621", json!({"posts":[]}), "order:rank".to_owned()),
        ("danbooru", json!([]), "order:rank".to_owned()),
        (
            "moebooru",
            json!([]),
            format!("order:score date:{yesterday}..{today}"),
        ),
        ("sankaku", json!([]), "order:popular".to_owned()),
        (
            "szurubooru",
            json!({"results":[]}),
            format!("sort:score creation-time:{yesterday}..{today}"),
        ),
    ] {
        let f = fixture(body.to_string(), "application/json").await;
        let s = Search {
            tags: vec!["canine".into()],
            sort: "hot".into(),
            ..Default::default()
        };
        search(&t, &site(engine, &f.base), &s).await.unwrap();
        let requested = f.requests.lock().unwrap()[0].0.clone();
        let url = Url::parse(&format!("{}{requested}", f.base)).unwrap();
        let sent = url
            .query_pairs()
            .find(|(name, _)| name == "tags" || name == "query")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(sent, format!("canine {expected}"), "{engine}");
    }
}
#[tokio::test]
async fn gelbooru_hot_finds_its_window_after_an_empty_answer() {
    let unix = |s: i64| {
        OffsetDateTime::from_unix_timestamp(s)
            .unwrap()
            .format(&Rfc3339)
            .unwrap()
    };
    let now = OffsetDateTime::now_utc();
    let at = now.unix_timestamp();
    let f = fixture_answers(
        vec![
            String::new(),
            // `change` is the last edit: the window follows the upload date beside it.
            format!(
                r#"<posts><post id="1000000" change="{}" created_at="{}"/></posts>"#,
                at + 7,
                unix(at)
            ),
            format!(
                r#"<posts><post id="900000" change="{}" created_at="{}"/></posts>"#,
                at + 9,
                unix(at - 100_000)
            ),
            "<posts/>".into(),
        ],
        "text/xml",
    )
    .await;
    search(
        &Transport {
            allow_loopback: true,
        },
        &site("gelbooru", &f.base),
        &Search {
            sort: "hot".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let requests = f.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    let url = Url::parse(&format!("{}{}", f.base, requests[3].0)).unwrap();
    // The samples say one post a second, so an ID is as far back as its time.
    let start = (now.date() - time::Duration::days(1))
        .midnight()
        .assume_utc()
        .unix_timestamp();
    assert!(url.query_pairs().any(|(name, value)| name == "tags"
        && value == format!("sort:score id:>{}", 1_000_000 - (at - start))));
}
#[tokio::test]
async fn callers_of_one_e621_read_share_its_failure_and_a_later_read_asks_again() {
    use axum::{routing::get, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let app = Router::new().route(
        "/posts/1.json",
        get(move || {
            let count = count.clone();
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let site = site("e621", &base);
    let t = Transport {
        allow_loopback: true,
    };
    let (first, second) = tokio::join!(e621_post(&t, &site, "1"), e621_post(&t, &site, "1"));
    assert!(first.is_err() && second.is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert!(e621_post(&t, &site, "1").await.is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    server.abort();
}
#[tokio::test]
async fn an_e621_read_nobody_waits_for_leaves_nothing_behind() {
    use axum::{routing::get, Router};
    let app = Router::new().route(
        "/posts/1.json",
        get(|| async {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            "{}"
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let site = site("e621", &base);
    let t = Transport {
        allow_loopback: true,
    };
    let stopped = tokio::time::timeout(
        std::time::Duration::from_millis(50),
        e621_post(&t, &site, "1"),
    )
    .await;
    assert!(stopped.is_err());
    let key = (site.id.clone(), site.base.clone(), "1".to_owned());
    assert!(!E621_READS.get().unwrap().lock().unwrap().contains_key(&key));
    server.abort();
}
#[test]
fn gelbooru_dates_are_read() {
    assert_eq!(
        timestamp(&json!("Tue Nov 17 15:00:51 +0100 2026")),
        "2026-11-17T15:00:51+01:00"
    );
}
#[tokio::test]
async fn e621_reads_the_post_format_of_its_api_v2() {
    let post = json!({"id":7,
            "files":{"meta":{"md5":"abc","ext":"webm","size":10},"original":{"width":640,"height":480,"url":"https://cdn.example.com/file.webm"},
                "preview":{"jpg":"https://cdn.example.com/thumb.jpg"},"sample":{"jpg":"https://cdn.example.com/sample.jpg"}},
            "stats":{"score":{"total":22},"fav_count":5,"is_favorited":true,"vote":-1,"comment_count":2},
            "flags":{"deleted":false},"has":{"children":true},"relationships":{"parent_id":4,"children":[9]},"pools":[3],
            "tags":{"artist":["test_artist"],"species":["canine"]}});
    let t = Transport {
        allow_loopback: true,
    };
    let check = |p: &Value| {
        assert_eq!(p["fileUrl"], "https://cdn.example.com/file.webm");
        assert_eq!(p["previewUrl"], "https://cdn.example.com/thumb.jpg");
        assert_eq!(
            (p["width"].clone(), p["height"].clone()),
            (json!(640.0), json!(480.0))
        );
        assert_eq!(
            (p["score"].clone(), p["favCount"].clone()),
            (json!(22.0), json!(5.0))
        );
        assert_eq!(
            (
                p["md5"].clone(),
                p["fileExt"].clone(),
                p["fileSize"].clone()
            ),
            (json!("abc"), json!("webm"), json!(10.0))
        );
        assert_eq!(
            (p["parentId"].clone(), p["hasChildren"].clone()),
            (json!("4"), json!(true))
        );
        assert_eq!(p["poolIds"], json!(["3"]));
        assert_eq!(
            (p["favorited"].clone(), p["voted"].clone()),
            (json!(true), json!(-1))
        );
        assert_eq!(p["commentCount"], 2);
        assert!(p["tags"]
            .as_array()
            .unwrap()
            .contains(&json!({"tag":"test_artist","category":"artist"})));
    };
    let list = fixture(json!([post]).to_string(), "application/json").await;
    let posts = search(&t, &site("e621", &list.base), &Search::default())
        .await
        .unwrap();
    check(&posts[0]);
    let one = fixture(post.to_string(), "application/json").await;
    check(
        &single(&t, &site("e621", &one.base), "7")
            .await
            .unwrap()
            .unwrap(),
    );
    let mut requests = list.requests.lock().unwrap().clone();
    requests.extend(one.requests.lock().unwrap().iter().cloned());
    for (path, _) in requests {
        assert!(path.contains("mode=extended"), "{path}");
    }
}
#[test]
fn only_sites_whose_search_has_the_text_say_what_it_is() {
    let post = json!({"id":1,"description":"[b]Fake[/b]"});
    let e621 = normalize(&site("e621", "https://example.com"), &post).unwrap();
    assert_eq!(e621["description"], "**Fake**");
    let none = json!({"id":1});
    let silent = normalize(&site("e621", "https://example.com"), &none).unwrap();
    assert!(silent["description"].is_null() && silent.get("description").is_some());
    let danbooru = normalize(&site("danbooru", "https://example.com"), &none).unwrap();
    assert!(danbooru.get("description").is_none());
}
#[test]
fn e621_and_danbooru_give_the_length_of_a_video() {
    let e621 = normalize(
        &site("e621", "https://example.com"),
        &json!({"id":1,"duration":12.5}),
    )
    .unwrap();
    assert_eq!(e621["duration"], 12.5);
    let danbooru = normalize(
        &site("danbooru", "https://example.com"),
        &json!({"id":1,"media_asset":{"duration":3.0}}),
    )
    .unwrap();
    assert_eq!(danbooru["duration"], 3.0);
    let gelbooru = normalize(
        &site("gelbooru", "https://example.com"),
        &json!({"id":1,"duration":9}),
    )
    .unwrap();
    assert!(gelbooru["duration"].is_null());
}
#[test]
fn only_e621_says_how_many_comments_a_post_has() {
    let post = json!({"id":1,"comment_count":0});
    let e621 = normalize(&site("e621", "https://example.com"), &post).unwrap();
    assert_eq!(e621["commentCount"], 0);
    let danbooru = normalize(&site("danbooru", "https://example.com"), &post).unwrap();
    assert!(danbooru.get("commentCount").is_none());
}
#[test]
fn malformed_responses_and_private_media_are_not_presented_as_empty_results() {
    let site = site("e621", "https://example.com");
    assert!(entries(&site, &json!({"success":false})).is_err());
    assert!(normalize(&site, &json!({"id":"../../secret"})).is_err());
    assert!(normalize(
        &site,
        &json!({"id":1,"file":{"url":"http://127.0.0.1/private"}})
    )
    .is_err());
    let s = site.clone();
    let mut s = Site {
        engine: "danbooru".into(),
        ..s
    };
    assert!(normalize(&s, &json!({"id":1,"tag_string_artist":true})).is_err());
    s.engine = "shimmie".into();
    assert!(shimmie(&s, "<html><body>Challenge</body></html>").is_err());
    assert!(shimmie(&s, "<posts><post id='1' tags='plain' broken></posts>").is_err());
}
#[tokio::test]
async fn redirects_never_forward_credentials_to_another_origin() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(any(|| async {
        (
            axum::http::StatusCode::FOUND,
            [("location", "https://example.com/steal")],
        )
    }));
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let result = Transport {
        allow_loopback: true,
    }
    .json(
        Url::parse(&base).unwrap(),
        headers(&site("e621", &base), false).unwrap(),
    )
    .await;
    task.abort();
    assert!(result.is_err());
    let message = result.unwrap_err().to_string();
    assert!(!message.contains("fake-key"));
    assert!(!message.contains("fake-user"));
}
#[test]
fn search_pages_by_each_engine_s_own_parameter() {
    let page = |engine, page, before| {
        page_param(
            engine,
            &Search {
                page,
                before,
                ..Default::default()
            },
        )
    };
    assert_eq!(page("gelbooru", 3, None), ("pid", "2".into()));
    assert_eq!(page("gelbooru", 3, Some(90)), ("pid", "0".into()));
    assert_eq!(page("e621", 3, Some(90)), ("page", "b90".into()));
    assert_eq!(page("danbooru", 3, None), ("page", "3".into()));
    assert_eq!(page("moebooru", 2, Some(90)), ("page", "2".into()));
    assert!(search_path("unknown").is_err());
}
#[test]
fn philomena_searches_its_tags_within_the_sort_s_dates() {
    let period = Some((date("2026-10-06").unwrap(), date("2026-10-13").unwrap()));
    let query = |tags: &[&str], sort: &str| {
        philomena_query(
            &Search {
                tags: tags.iter().map(|t| t.to_string()).collect(),
                sort: sort.into(),
                ..Default::default()
            },
            period,
        )
    };
    assert_eq!(query(&[], "new"), ("*".into(), "created_at"));
    assert_eq!(
        query(&["pony", "safe"], "popular"),
        (
            "(pony AND safe) AND created_at.gte:2026-10-06 AND created_at.lte:2026-10-13".into(),
            "score"
        )
    );
    let (hot, field) = query(&["pony"], "hot");
    assert!(hot.starts_with("(pony) AND created_at.gte:"));
    assert_eq!(field, "wilson_score");
}
#[tokio::test]
async fn a_search_total_comes_from_each_engine_that_reports_one() {
    let t = Transport {
        allow_loopback: true,
    };
    let s = Search {
        tags: vec!["canine".into()],
        sort: "popular".into(),
        window: "week".into(),
        date: date("2026-10-13").unwrap(),
        ..Default::default()
    };
    let f = fixture(
        json!({"counts":{"posts":51234}}).to_string(),
        "application/json",
    )
    .await;
    assert_eq!(
        total(&t, &site("danbooru", &f.base), &s).await.unwrap(),
        Some(51234)
    );
    let asked = f.requests.lock().unwrap()[0].0.clone();
    assert!(asked.starts_with("/counts/posts.json?"), "{asked}");
    let u = Url::parse(&format!("{}{asked}", f.base)).unwrap();
    let q: std::collections::HashMap<_, _> = u.query_pairs().collect();
    assert_eq!(q["tags"], "canine order:score date:2026-10-12..2026-10-18");

    let new = Search {
        tags: vec!["canine".into()],
        ..Default::default()
    };
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?><posts count="48213" offset="0"><post id="7" file_url="https://img.example/7.png"/></posts>"#;
    let f = fixture(xml.into(), "text/xml").await;
    assert_eq!(
        total(&t, &site("gelbooru", &f.base), &new).await.unwrap(),
        Some(48213)
    );
    let asked = f.requests.lock().unwrap()[0].0.clone();
    let u = Url::parse(&format!("{}{asked}", f.base)).unwrap();
    let q: std::collections::HashMap<_, _> = u.query_pairs().collect();
    assert_eq!(
        (q["tags"].as_ref(), q["limit"].as_ref(), q["page"].as_ref()),
        ("canine", "1", "dapi")
    );
    assert!(
        !q.contains_key("json"),
        "the count is only in the XML list: {q:?}"
    );

    // A list without a count, a refusal or an empty answer give no number rather than a wrong one.
    for body in [
        "<posts offset=\"0\"></posts>",
        "<response success=\"false\" reason=\"Too deep\"/>",
        "",
    ] {
        let f = fixture(body.into(), "text/xml").await;
        assert_eq!(
            total(&t, &site("gelbooru", &f.base), &new).await.unwrap(),
            None,
            "{body}"
        );
    }
    let f = fixture(
        json!({"counts":{"posts":null}}).to_string(),
        "application/json",
    )
    .await;
    assert_eq!(
        total(&t, &site("danbooru", &f.base), &new).await.unwrap(),
        None
    );

    let f = fixture("{}".into(), "application/json").await;
    assert_eq!(total(&t, &site("e621", &f.base), &new).await.unwrap(), None);
    assert!(
        f.requests.lock().unwrap().is_empty(),
        "e621 has no total to ask for"
    );
}
