use super::*;
#[tokio::test]
async fn spaces_furaffinity_pages_but_not_its_media_hosts() {
    let media = Url::parse("https://t.furaffinity.net/1@400-1.jpg").unwrap();
    let started = tokio::time::Instant::now();
    for _ in 0..3 {
        pace(&media).await;
    }
    assert!(started.elapsed() < Duration::from_millis(500));
    let page = Url::parse("https://www.furaffinity.net/view/1/").unwrap();
    let started = tokio::time::Instant::now();
    pace(&page).await;
    pace(&page).await;
    assert!(started.elapsed() >= Duration::from_millis(900));
}
#[test]
fn only_a_refused_file_request_needs_the_browser() {
    for own in [200, 206, 404, 500, 502, 504, 522] {
        assert!(answered_by_host(own), "{own}");
    }
    for refusal in [301, 401, 403, 429] {
        assert!(!answered_by_host(refusal), "{refusal}");
    }
}
/// Serves one file of 30 bytes: a byte a second, or only its first byte.
async fn slow_file(stalls: bool) -> Url {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file.gif", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = socket.read(&mut [0; 4096]).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 30\r\n\r\n0")
            .await
            .unwrap();
        if stalls {
            std::future::pending::<()>().await;
        }
        for _ in 1..30 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if socket.write_all(b"0").await.is_err() {
                return;
            }
        }
    });
    Url::parse(&url).unwrap()
}
#[tokio::test]
async fn a_download_ends_when_its_data_stops_not_while_it_is_slow() {
    let t = Transport {
        allow_loopback: true,
    };
    let read = |url: Url| async {
        let mut response = t.download(url, HeaderMap::new()).await.unwrap();
        let mut size = 0;
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len();
        }
        Ok::<_, reqwest::Error>(size)
    };
    let (slow, stalled) = tokio::join!(
        read(slow_file(false).await),
        tokio::time::timeout(TIMEOUT * 2, read(slow_file(true).await))
    );
    assert_eq!(slow.unwrap(), 30);
    assert!(stalled
        .expect("the stalled download never ended")
        .unwrap_err()
        .is_timeout());
}
#[test]
fn a_pause_after_a_429_doubles_and_follows_what_the_site_asks_up_to_a_limit() {
    assert_eq!(pause_after(1, None), Duration::from_secs(5));
    assert_eq!(pause_after(3, None), Duration::from_secs(20));
    assert_eq!(
        pause_after(1, Some(Duration::from_secs(30))),
        Duration::from_secs(30)
    );
    assert_eq!(pause_after(40, None), LONGEST_PAUSE);
    assert_eq!(
        pause_after(1, Some(Duration::from_secs(3600))),
        LONGEST_PAUSE
    );
}
#[test]
fn a_success_sent_before_a_429_does_not_end_the_pause() {
    let target = Url::parse("https://pause.example/posts").unwrap();
    let before = Instant::now();
    note(&target, 429, None, before);
    note(&target, 200, None, before);
    assert!(pausing(&target).is_some());
    note(&target, 200, None, Instant::now());
    assert!(pausing(&target).is_none());
}
#[test]
fn answers_to_requests_sent_before_the_pause_add_no_strike() {
    let target = Url::parse("https://burst.example/posts").unwrap();
    let before = Instant::now();
    for _ in 0..4 {
        note(&target, 429, None, before);
    }
    let strikes =
        |target: &Url| LIMITED.lock().unwrap().as_ref().unwrap()[&site_key(target)].strikes;
    assert_eq!(strikes(&target), 1);
    note(&target, 429, None, Instant::now());
    assert_eq!(strikes(&target), 2);
}
/// Forgets the pause a test's 429s left on its local server. The pauses are shared by the whole
/// process and kept by host and port, so once the server stops, another test that is given the
/// same port would be refused without asking.
struct ForgetPause(String);
impl Drop for ForgetPause {
    fn drop(&mut self) {
        if let Some(sites) = LIMITED.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            sites.remove(&self.0);
        }
    }
}
#[tokio::test]
async fn requests_waiting_for_a_slot_are_not_sent_once_the_site_pauses() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let app = axum::Router::new().fallback(|| async {
        ASKED.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(200)).await;
        axum::http::StatusCode::TOO_MANY_REQUESTS
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let _task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // Declared after the server, so it is dropped while the server still holds the port.
    let _pause = ForgetPause(site_key(&Url::parse(&base).unwrap()));
    let t = Transport {
        allow_loopback: true,
    };
    let asks = (0..3 * NETWORK_CONCURRENCY).map(|i| {
        let target = Url::parse(&format!("{base}/{i}.jpg")).unwrap();
        t.bytes(target, HeaderMap::new(), 1024)
    });
    for answer in futures_util::future::join_all(asks).await {
        assert!(answer.is_err());
    }
    // Other tests may hold some of the shared slots, so fewer can be sent at first.
    let asked = ASKED.load(Ordering::SeqCst);
    assert!(
        (1..=NETWORK_CONCURRENCY).contains(&asked),
        "asked {asked} times"
    );
}
#[tokio::test]
async fn a_site_that_answered_429_is_asked_nothing_until_its_pause_ends() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let app = axum::Router::new().route(
        "/posts",
        axum::routing::get(|| async {
            ASKED.fetch_add(1, Ordering::SeqCst);
            axum::http::StatusCode::TOO_MANY_REQUESTS
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = Url::parse(&format!("http://{}/posts", listener.local_addr().unwrap())).unwrap();
    let _task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let _pause = ForgetPause(site_key(&target));
    let t = Transport {
        allow_loopback: true,
    };
    let limited = |r: Result<reqwest::Response>| {
        matches!(
            r,
            Err(Error::Refused {
                code: "BOORU_RATE_LIMITED",
                ..
            })
        )
    };

    assert!(limited(t.download(target.clone(), HeaderMap::new()).await));
    let asked = ASKED.load(Ordering::SeqCst);
    assert_eq!(asked, 1, "the request asked again during its own pause");
    // Another part of the app asks the same site while it pauses.
    assert!(limited(t.download(target.clone(), HeaderMap::new()).await));
    let write = t.write(target.clone(), HeaderMap::new(), reqwest::Method::GET, None);
    assert!(limited(write.await));
    assert_eq!(
        ASKED.load(Ordering::SeqCst),
        asked,
        "the site was asked again"
    );

    note(&target, 200, None, Instant::now());
    assert!(limited(t.download(target.clone(), HeaderMap::new()).await));
    assert!(
        ASKED.load(Ordering::SeqCst) > asked,
        "the pause did not end"
    );
}
#[test]
fn a_file_from_the_browser_engine_says_what_it_is() {
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0];
    let response = file_response(200, jpeg).unwrap();
    assert_eq!(
        response.headers()[reqwest::header::CONTENT_TYPE],
        "image/jpeg"
    );
    let page = file_response(200, b"<html>check</html>".to_vec()).unwrap();
    let page_type = page.headers().get(reqwest::header::CONTENT_TYPE);
    assert!(page_type.is_none_or(|t| !t.to_str().unwrap().starts_with("image/")));
}
#[test]
fn an_offline_site_error_carries_a_code_and_others_do_not() {
    assert_eq!(site_error("s", "Site", OFFLINE)["code"], "SITE_OFFLINE");
    assert!(site_error("s", "Site", status_message(403))["code"].is_null());
}
#[tokio::test]
async fn an_offline_site_is_named_as_offline_not_as_a_refusal() {
    for status in [502, 503, 504, 522] {
        assert!(status_message(status).contains("offline"), "{status}");
    }
    assert!(status_message(500).contains("problem of its own"));
    let answer = |status: u16, page: &'static str| {
        reqwest::Response::from(
            axum::http::Response::builder()
                .status(status)
                .body(page)
                .unwrap(),
        )
    };
    let error = rejected(answer(503, ""), "refused").await.to_string();
    assert!(error.contains("offline"), "{error}");
    assert_eq!(
        rejected(answer(403, "<title>Denied</title>"), "refused")
            .await
            .to_string(),
        "refused"
    );
    assert_eq!(
        rejected(
            answer(403, "<title>FA is temporarily offline!</title>"),
            "refused"
        )
        .await
        .to_string(),
        OFFLINE
    );
}
#[test]
fn blocks_private_reserved_and_embedded_targets() {
    for addr in [
        "127.0.0.1",
        "10.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "198.18.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "2002:7f00:1::",
        "2001:db8::1",
        "64:ff9b::7f00:1",
    ] {
        assert!(!public_ip(addr.parse().unwrap()), "{addr}");
    }
    for addr in ["1.1.1.1", "2606:4700:4700::1111"] {
        assert!(public_ip(addr.parse().unwrap()));
    }
}
#[tokio::test]
async fn requests_to_one_site_share_a_connection() {
    use axum::{extract::ConnectInfo, routing::get, Router};
    let peers = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = peers.clone();
    let app = Router::new().route(
        "/",
        get(
            move |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                seen.lock().unwrap().push(peer);
                "ok"
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    let t = Transport {
        allow_loopback: true,
    };
    for _ in 0..2 {
        t.text(url.clone(), HeaderMap::new()).await.unwrap();
    }
    let peers = peers.lock().unwrap();
    assert_eq!(peers.len(), 2);
    assert_eq!(peers[0], peers[1]);
    task.abort();
}
#[tokio::test]
async fn an_offline_page_behind_a_refusal_names_the_outage_not_the_account() {
    use axum::{http::StatusCode, routing::get, Router};
    let app = Router::new()
            .route(
                "/offline",
                get(|| async {
                    (
                        StatusCode::FORBIDDEN,
                        "<!doctype html><html><title>FA is temporarily offline!</title><p>Back soon</p>",
                    )
                }),
            )
            .route(
                "/denied",
                get(|| async { (StatusCode::FORBIDDEN, "<title>Access denied</title>") }),
            );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let t = Transport {
        allow_loopback: true,
    };
    let message = |path: &str| {
        let t = t.clone();
        let url = Url::parse(&format!("{base}{path}")).unwrap();
        async move {
            match t.download(url, HeaderMap::new()).await {
                Err(Error::Remote(m)) => m,
                _ => panic!("expected a remote error"),
            }
        }
    };
    assert_eq!(message("/offline").await, OFFLINE);
    assert_eq!(message("/denied").await, status_message(403));
    task.abort();
}
#[tokio::test]
async fn names_a_cloudflare_challenge_instead_of_blaming_credentials() {
    use axum::{http::StatusCode, response::IntoResponse, routing::get, Router};
    let flaky = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = Router::new()
        .route(
            "/challenge",
            get(|| async {
                (
                    StatusCode::FORBIDDEN,
                    [("cf-mitigated", "challenge")],
                    "<title>Just a moment...</title>",
                )
            }),
        )
        .route("/denied", get(|| async { StatusCode::FORBIDDEN }))
        .route("/busy", get(|| async { StatusCode::TOO_MANY_REQUESTS }))
        .route(
            "/flaky",
            get(move || {
                let hits = flaky.clone();
                async move {
                    // Only the first request of each pair is challenged.
                    if hits
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                        .is_multiple_of(2)
                    {
                        (StatusCode::FORBIDDEN, [("cf-mitigated", "challenge")]).into_response()
                    } else {
                        StatusCode::OK.into_response()
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let t = Transport {
        allow_loopback: true,
    };
    let message = |r: Result<reqwest::Response>| match r {
        Err(Error::Remote(m)) => m,
        _ => panic!("expected a remote error"),
    };
    let at = |path: &str| Url::parse(&format!("{base}{path}")).unwrap();
    let code = |r: Result<reqwest::Response>| match r {
        Err(Error::Refused { code, message }) => (code, message),
        _ => panic!("expected a refusal the client can retry"),
    };
    // A favorite is a write: it must carry the code too, or the client
    // shows the error at once instead of retrying.
    for (path, expected) in [
        ("/challenge", "BOORU_CAPTCHA"),
        ("/busy", "BOORU_RATE_LIMITED"),
    ] {
        assert_eq!(
            code(t.download(at(path), HeaderMap::new()).await).0,
            expected
        );
        assert_eq!(
            code(
                t.write(at(path), HeaderMap::new(), reqwest::Method::GET, None)
                    .await
            )
            .0,
            expected
        );
    }
    // The 429s above left the site pausing; a later success is what ends that.
    note(&at("/"), 200, None, Instant::now());
    // Cloudflare challenges only some requests: a later attempt goes through.
    assert!(t.download(at("/flaky"), HeaderMap::new()).await.is_ok());
    assert!(t
        .write(at("/flaky"), HeaderMap::new(), reqwest::Method::GET, None)
        .await
        .is_ok());
    let (_, challenged) = code(t.download(at("/challenge"), HeaderMap::new()).await);
    assert!(challenged.contains("Cloudflare"), "{challenged}");
    assert!(!challenged.contains("API key"), "{challenged}");
    let denied = message(
        t.download(
            Url::parse(&format!("{base}/denied")).unwrap(),
            HeaderMap::new(),
        )
        .await,
    );
    assert!(denied.contains("API key"), "{denied}");
    task.abort();
}

#[test]
fn only_errors_that_say_nothing_about_the_post_count_as_the_site_being_unavailable() {
    for status in [429, 500, 503, 522] {
        let error = match status {
            429 => rate_limited(),
            _ => remote(status_message(status)),
        };
        assert!(site_unavailable(&error), "{status}");
    }
    for message in [
        NO_ANSWER,
        LOOKUP_TIMED_OUT,
        crate::browser::UNREACHABLE,
        crate::browser::STOPPED,
    ] {
        assert!(site_unavailable(&remote(message)), "{message}");
    }
    assert!(site_unavailable(&captcha()));
    assert!(!site_unavailable(&remote(status_message(404))));
    assert!(!site_unavailable(&remote(status_message(403))));
    assert!(!site_unavailable(&Error::Invalid("bad".into())));
}
