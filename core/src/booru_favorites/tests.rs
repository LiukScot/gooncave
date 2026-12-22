use super::*;
use axum::{
    extract::{Request, State},
    response::IntoResponse,
    routing::any,
    Router,
};
use std::sync::{Arc, Mutex};
fn site(engine: &str, base: String) -> Site {
    Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: engine.into(),
        base,
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: Some("a=fake;b=fake".into()),
        enabled: true,
        public: Value::Null,
    }
}
/// Whether the site holds the favorite, and every request it got: method, path, credential.
type SiteState = Arc<Mutex<(bool, Vec<(String, String, String)>)>>;
struct Fixture {
    base: String,
    state: SiteState,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn fixture(engine: &str) -> Fixture {
    let state = Arc::new(Mutex::new((false, Vec::new())));
    let e = engine.to_owned();
    let e2 = e.clone();
    let app=Router::new().fallback(any(move |State(state):State<SiteState>,request:Request|{
            let e=e2.clone();async move {
                let method=request.method().to_string();let path=request.uri().to_string();let auth=request.headers().get(if matches!(e.as_str(),"e621"|"danbooru"){"authorization"}else{"cookie"}).and_then(|s|s.to_str().ok()).unwrap_or("").to_owned();
                let bytes=axum::body::to_bytes(request.into_body(),1024).await.unwrap();
                let mut s=state.lock().unwrap();s.1.push((method.clone(),path.clone(),auth));
                if path.starts_with("/favorites.json") && method=="POST" {assert_eq!(bytes.as_ref(),b"post_id=7");s.0=true;return axum::http::StatusCode::CREATED.into_response();}
                if path.starts_with("/favorites/7.json") && method=="DELETE" {s.0=false;return axum::http::StatusCode::NO_CONTENT.into_response();}
                if path.starts_with("/posts.json") {let rows=if s.0{vec![json!({"id":7,"file":{"url":null},"tags":{},"pools":[],"relationships":{},"tag_string":""})]}else{vec![]};return axum::Json(if e=="e621"{json!({"posts":rows})}else{json!(rows)}).into_response();}
                if path.starts_with("/view/"){return axum::response::Html(format!("<a href='/{}fav/7/?key=fake'>Favorite</a>",if s.0{"un"}else{""})).into_response();}
                if path.starts_with("/fav/") || path.starts_with("/unfav/"){s.0=path.starts_with("/fav/");return (axum::http::StatusCode::FOUND,[("location","http://127.0.0.1:1/do-not-follow")]).into_response();}
                if path.starts_with("/public/addfav.php") {s.0=true;return axum::http::StatusCode::OK.into_response();}
                if path.contains("s=delete"){s.0=false;return (axum::http::StatusCode::FOUND,[("location","/index.php?page=favorites&s=view")]).into_response();}
                axum::response::Html(format!("<h1>Favorites</h1>{}",if s.0{"<a href='/index.php?page=post&amp;s=view&amp;id=7'>Post</a>"}else{"No favorites"})).into_response()
            }
        })).with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Fixture { base, state, task }
}
#[tokio::test]
async fn favorites_write_with_credentials_and_confirm_cookie_actions_for_all_supported_engines() {
    let t = Transport {
        allow_loopback: true,
    };
    for engine in ["e621", "danbooru", "gelbooru", "furaffinity"] {
        let f = fixture(engine).await;
        let s = site(engine, f.base.clone());
        set(&t, &s, "7", true).await.unwrap();
        assert!(f.state.lock().unwrap().0, "{engine}");
        set(&t, &s, "7", true).await.unwrap();
        set(&t, &s, "7", false).await.unwrap();
        assert!(!f.state.lock().unwrap().0, "{engine}");
        let state = f.state.lock().unwrap();
        assert!(
            state.1.iter().all(|(_, _, auth)| !auth.is_empty()),
            "{engine}"
        );
        if engine == "furaffinity" {
            assert_eq!(
                state
                    .1
                    .iter()
                    .filter(|(_, path, _)| path.starts_with("/fav/"))
                    .count(),
                1
            );
        }
    }
}
#[tokio::test]
async fn favoriting_a_post_the_site_deleted_says_so_instead_of_blaming_the_account() {
    let t = Transport {
        allow_loopback: true,
    };
    // Post 9 was deleted; post 7 exists. e621 refuses a favorite on either with 422 here.
    let app = Router::new().fallback(any(|request: Request| async move {
            let path = request.uri().path().to_owned();
            match path.as_str() {
                "/favorites.json" => axum::http::StatusCode::UNPROCESSABLE_ENTITY.into_response(),
                "/posts/9.json" => axum::Json(json!({"post": {"id": 9, "flags": {"deleted": true}}})).into_response(),
                "/posts/7.json" => axum::Json(json!({"post": {"id": 7, "flags": {"deleted": false}, "file": {"url": null}, "tags": {}, "pools": [], "relationships": {}}})).into_response(),
                "/posts.json" => axum::Json(json!({"posts": []})).into_response(),
                "/view/9/" => axum::response::Html("<p>The submission you are trying to find is not in our database.</p>").into_response(),
                _ => axum::http::StatusCode::NOT_FOUND.into_response(),
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let e621 = site("e621", base.clone());
    assert!(matches!(
        set(&t, &e621, "9", true).await,
        Err(Error::Gone(_))
    ));
    assert!(matches!(
        set(&t, &e621, "7", true).await,
        Err(Error::Remote(_))
    ));
    let fa = site("furaffinity", base);
    assert!(matches!(set(&t, &fa, "9", true).await, Err(Error::Gone(_))));
    // Removing a favorite from a deleted submission has nothing to do.
    set(&t, &fa, "9", false).await.unwrap();
    task.abort();
}
#[tokio::test]
async fn a_gelbooru_unfavorite_sends_one_request_and_reports_an_ended_session() {
    let t = Transport {
        allow_loopback: true,
    };
    let f = fixture("gelbooru").await;
    f.state.lock().unwrap().0 = true;
    set(&t, &site("gelbooru", f.base.clone()), "7", false)
        .await
        .unwrap();
    assert_eq!(
        f.state.lock().unwrap().1.len(),
        1,
        "no favorites page is read"
    );

    let app = Router::new().fallback(any(|| async {
        (
            axum::http::StatusCode::FOUND,
            [("location", "/index.php?page=account&s=login&code=00")],
        )
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let error = set(&t, &site("gelbooru", base), "7", false)
        .await
        .unwrap_err()
        .to_string();
    task.abort();
    assert!(error.contains("Sign in again"), "{error}");
}
#[test]
fn html_pagination_requires_real_favorites_and_keeps_cursors_on_the_site() {
    let s = site("furaffinity", "https://www.furaffinity.net".into());
    let u = Url::parse("https://www.furaffinity.net/favorites/fake/").unwrap();
    let html="<div id='pageid-favorites'><div id='gallery-favorites'><a href='/view/7/'>post</a><a href='/view/7/'>duplicate</a></div><form action='/favorites/fake/2/next'></form><a href='https://evil.example/'>Next</a></div>";
    let (ids, next) = html_page(&s, &u, html).unwrap();
    assert_eq!(ids, vec!["7"]);
    assert_eq!(next.unwrap().path(), "/favorites/fake/2/next");
    assert!(html_page(&s, &u, "<form>Login</form>").is_err());
    assert!(fa_action(
        &s,
        "7",
        "<a href='https://evil.example/fav/7/?key=fake'>Add</a>"
    )
    .is_err());
    assert!(fa_missing("<div class='section-body'>The submission you are trying to find is not in our database.</div>"));
    assert!(!fa_missing("<form>Login</form>"));
}
#[test]
fn unexpected_empty_gelbooru_pages_are_errors_not_removed_favorites() {
    let s = site("gelbooru", "https://example.org".into());
    let u = Url::parse("https://example.org/index.php?page=favorites").unwrap();
    assert!(html_page(&s, &u, "<h1>Favorites</h1><p>Log in to continue</p>").is_err());
    assert!(html_page(&s, &u, "<h1>Favorites</h1><p>No favorites</p>")
        .unwrap()
        .0
        .is_empty());
}

#[test]
fn a_short_gelbooru_page_with_a_next_link_is_not_the_last() {
    let s = site("gelbooru", "https://example.org".into());
    let at = |pid: usize| {
        Url::parse(&format!(
            "https://example.org/index.php?page=favorites&s=view&id=5&pid={pid}"
        ))
        .unwrap()
    };
    let post = "<a href='index.php?page=post&s=view&id=7'>post</a>";
    let link = |pid: usize| {
        format!("<a href='#' onclick=\"document.location='?page=favorites&amp;s=view&amp;id=5&amp;pid={pid}'; return false;\">page</a>")
    };
    let back = link(0);
    let posts = [json!({"remoteId": "7"})];

    let on = format!("<div id='paginator'>{back}{}</div>", link(100));
    let (ids, next) = html_page(&s, &at(50), &format!("Favorites {post}{on}")).unwrap();
    assert_eq!(ids, ["7"]);
    assert_eq!(next.as_ref(), Some(&at(100)));
    assert!(!last_page(&s, &posts, next.as_ref()));
    // Every post of the page was deleted, or the links are plain ones.
    let (ids, next) = html_page(&s, &at(50), &format!("Favorites {on}")).unwrap();
    assert!(ids.is_empty() && !last_page(&s, &[], next.as_ref()));
    let plain =
        "<div id='paginator'><a href='?page=favorites&amp;s=view&amp;id=5&amp;pid=50'>2</a></div>";
    let (_, next) = html_page(&s, &at(0), &format!("Favorites {post}{plain}")).unwrap();
    assert_eq!(next, Some(at(50)));

    let last = format!("Favorites {post}<div id='paginator'>{back}</div>");
    let (_, next) = html_page(&s, &at(100), &last).unwrap();
    assert!(last_page(&s, &posts, next.as_ref()));

    // A list of exactly 50, 100, … posts ends with a full page, and the next one is empty.
    let past = format!("Favorites <div id='paginator'>{back}</div>");
    assert!(html_page(&s, &at(150), &past).unwrap().0.is_empty());
    assert!(html_page(&s, &at(0), &past).is_err());
}

#[tokio::test]
async fn rejected_write_redirects_are_not_followed_and_secrets_stay_out_of_errors() {
    let app = Router::new().fallback(any(|| async {
        (
            axum::http::StatusCode::FOUND,
            [("location", "http://127.0.0.1:1/leak")],
        )
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s = site("e621", format!("http://{}", listener.local_addr().unwrap()));
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let error = set(
        &Transport {
            allow_loopback: true,
        },
        &s,
        "7",
        true,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(!error.contains("fake-key"));
    assert!(!error.contains("127.0.0.1"));
    task.abort();
}
/// Add-favorite calls, and list reads since the add went through.
type Calls = Arc<Mutex<(usize, Option<usize>)>>;
#[tokio::test]
async fn a_cookie_favorite_survives_a_server_error_and_a_list_that_updates_late() {
    // (add-favorite calls, list reads since the add went through)
    let state = Arc::new(Mutex::new((0, None::<usize>)));
    let app = Router::new()
        .fallback(any(
            |State(state): State<Calls>, request: Request| async move {
                let path = request.uri().to_string();
                let mut s = state.lock().unwrap();
                if path.starts_with("/public/addfav.php") {
                    s.0 += 1;
                    if s.0 == 1 {
                        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    s.1 = Some(0);
                    return axum::http::StatusCode::OK.into_response();
                }
                // The list shows the new favorite only from its second read.
                let shown = s.1.is_some_and(|reads| reads >= 1);
                if let Some(reads) = s.1.as_mut() {
                    *reads += 1;
                }
                axum::response::Html(if shown {
                    "<h1>Favorites</h1><a href='/index.php?page=post&amp;s=view&amp;id=7'>Post</a>"
                } else {
                    "<h1>Favorites</h1>No favorites"
                })
                .into_response()
            },
        ))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let t = Transport {
        allow_loopback: true,
    };
    set(&t, &site("gelbooru", base), "7", true).await.unwrap();
    assert_eq!(state.lock().unwrap().0, 2);
    task.abort();
}
