use super::*;
use axum::{body::to_bytes, extract::Request, routing::any, Router};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Remote {
    vote: i64,
    favorite: bool,
    writes: Vec<String>,
}

#[tokio::test]
async fn repeated_votes_and_removals_are_idempotent_and_delete_only_our_vote() {
    for engine in ["e621", "danbooru", "szurubooru"] {
        let state = Arc::new(Mutex::new(Remote::default()));
        let app = Router::new()
            .fallback(any(
                |State(state): State<Arc<Mutex<Remote>>>, request: Request| async move {
                    let method = request.method().clone();
                    let path = request.uri().path().to_owned();
                    let query = request.uri().query().unwrap_or("").to_owned();
                    let headers = request.headers().clone();
                    let bytes = to_bytes(request.into_body(), 1024).await.unwrap();
                    let mut remote = state.lock().unwrap();
                    if method == Method::GET {
                        let value = if path.starts_with("/users/") {
                            json!({"id":11})
                        } else if path == "/post_votes.json" {
                            let parameters =
                                reqwest::Url::parse(&format!("http://localhost?{query}")).unwrap();
                            assert!(parameters
                                .query_pairs()
                                .any(|(name, value)| name == "search[user_id]" && value == "11"));
                            let mut votes =
                                vec![json!({"id":77,"user_id":22,"post_id":7,"is_deleted":false})];
                            if remote.vote != 0 {
                                votes.push(
                                    json!({"id":55,"user_id":11,"post_id":7,"is_deleted":false}),
                                );
                            }
                            json!(votes)
                        } else {
                            json!({"posts":[{"id":7,"vote":remote.vote}]})
                        };
                        return Json(value);
                    }
                    remote.writes.push(path.clone());
                    if path.ends_with("/favorite") {
                        remote.favorite = method == Method::POST;
                    } else if path == "/api/post/7/score" {
                        assert_eq!(method, Method::PUT);
                        assert_eq!(headers[CONTENT_TYPE], "application/json");
                        remote.vote = serde_json::from_slice::<Value>(&bytes).unwrap()["score"]
                            .as_i64()
                            .unwrap();
                    } else if method == Method::DELETE {
                        assert!(
                            ["/post_votes/55.json", "/posts/7/votes.json"].contains(&path.as_str())
                        );
                        remote.vote = 0;
                    } else {
                        assert_eq!(headers[CONTENT_TYPE], "application/x-www-form-urlencoded");
                        let values = reqwest::Url::parse(&format!(
                            "http://localhost?{}",
                            String::from_utf8(bytes.to_vec()).unwrap()
                        ))
                        .unwrap();
                        let values = values
                            .query_pairs()
                            .collect::<std::collections::HashMap<_, _>>();
                        let score = values["score"].parse::<i64>().unwrap();
                        remote.vote = if values.get("no_unvote").is_some_and(|v| v == "false")
                            && remote.vote == score
                        {
                            0
                        } else {
                            score
                        };
                    }
                    Json(json!({"ok":true}))
                },
            ))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let site = Site {
            id: "test".into(),
            name: "Test".into(),
            engine: engine.into(),
            base,
            username: Some("test-user".into()),
            key: Some("fake-key".into()),
            cookie: None,
            enabled: true,
            public: json!({}),
        };
        let transport = Transport {
            allow_loopback: true,
        };
        for score in [1, 1, -1, -1, 0, 0] {
            set(&transport, &site, "7", score).await.unwrap();
            assert_eq!(state.lock().unwrap().vote, score, "{engine}");
        }
        if engine == "szurubooru" {
            for desired in [true, true, false, false] {
                crate::booru_favorites::set(&transport, &site, "7", desired)
                    .await
                    .unwrap();
                assert_eq!(state.lock().unwrap().favorite, desired);
            }
        }
        assert!(!state
            .lock()
            .unwrap()
            .writes
            .iter()
            .any(|path| path.contains("77")));
        task.abort();
        let _ = task.await;
    }
}

#[tokio::test]
async fn missing_credentials_and_unsupported_engines_fail_before_network() {
    let mut site = Site {
        id: "test".into(),
        name: "Test".into(),
        engine: "e621".into(),
        base: "https://unused.invalid".into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: json!({}),
    };
    assert!(set(&Transport::default(), &site, "7", 1)
        .await
        .unwrap_err()
        .to_string()
        .contains("username and API key"));
    site.engine = "shimmie".into();
    assert!(set(&Transport::default(), &site, "7", 1)
        .await
        .unwrap_err()
        .to_string()
        .contains("supports voting"));
}
