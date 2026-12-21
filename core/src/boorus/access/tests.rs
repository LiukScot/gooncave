use super::*;
use axum::{extract::Request, response::IntoResponse, routing::any};

/// A site that answers searches with `search` and its account page with `account`.
async fn serve(
    search: &'static str,
    account: &'static str,
) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new().fallback(any(move |request: Request| async move {
        let query = request.uri().query().unwrap_or_default().to_owned();
        let body = if query.contains("page=account") {
            account
        } else {
            search
        };
        ([(reqwest::header::CONTENT_TYPE, "text/html")], body).into_response()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    (
        base,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}
fn gelbooru(base: &str, key: Option<&str>, cookie: Option<&str>) -> Site {
    Site {
        id: "s".into(),
        name: "Rule34".into(),
        engine: "gelbooru".into(),
        base: base.into(),
        username: Some("4141023".into()),
        key: key.map(Into::into),
        cookie: cookie.map(Into::into),
        enabled: true,
        public: Value::Null,
    }
}
const LOCAL: booru_http::Transport = booru_http::Transport {
    allow_loopback: true,
};
const SIGNED_IN: &str = "<a href='index.php?page=account&amp;s=login&amp;code=01'>Log out</a>";
const SIGNED_OUT: &str = "<a href='index.php?page=account&amp;s=login'>Log in</a>";

#[tokio::test]
async fn a_missing_key_is_named_and_the_sign_in_is_still_checked() {
    let (base, task) = serve(
        r#"<?xml version="1.0" encoding="UTF-8"?><error>Missing authentication. Go to api.rule34.xxx for more information</error>"#,
        SIGNED_IN,
    ).await;
    let access = check(&LOCAL, &gelbooru(&base, None, Some("pass_hash=fake"))).await;
    task.abort();
    assert_eq!(
        access["read"],
        json!({"state": "missing", "message": booru_engines::NEEDS_KEY})
    );
    assert_eq!(access["login"]["state"], "ok");
    assert_eq!(access["favorites"]["state"], "missing");
    assert_eq!(access["favorites"]["message"], "Add your API key.");
}

#[tokio::test]
async fn an_expired_sign_in_is_refused_while_reading_works() {
    let (base, task) = serve("<posts count='0' offset='0'></posts>", SIGNED_OUT).await;
    let access = check(&LOCAL, &gelbooru(&base, Some("key"), Some("pass_hash=old"))).await;
    task.abort();
    assert_eq!(access["read"]["state"], "ok");
    assert_eq!(access["login"]["state"], "refused");
    assert_eq!(access["favorites"]["state"], "refused");
}

#[tokio::test]
async fn every_credential_works() {
    let (base, task) = serve("<posts count='0' offset='0'></posts>", SIGNED_IN).await;
    let access = check(
        &LOCAL,
        &gelbooru(&base, Some("key"), Some("pass_hash=fake")),
    )
    .await;
    task.abort();
    assert_eq!(
        (
            &access["read"]["state"],
            &access["login"]["state"],
            &access["favorites"]["state"]
        ),
        (&json!("ok"), &json!("ok"), &json!("ok"))
    );
}

#[tokio::test]
async fn a_furaffinity_sign_in_is_not_checked_when_no_post_could_be_read() {
    let (base, task) = serve("<html>offline</html>", "").await;
    let mut site = gelbooru(&base, None, Some("a=fake;b=fake"));
    site.engine = "furaffinity".into();
    let access = check(&LOCAL, &site).await;
    task.abort();
    assert_eq!(access["read"]["state"], "refused");
    assert_eq!(access["login"]["state"], "unchecked");
    assert_eq!(access["favorites"]["state"], "unchecked");
}

#[test]
fn without_asking_the_site_only_missing_credentials_are_known() {
    let access = offline(&gelbooru("https://api.rule34.xxx", None, None));
    assert_eq!(access["read"]["state"], "unchecked");
    assert_eq!(
        access["login"],
        json!({"state": "missing", "message": "Not signed in."})
    );
    assert_eq!(access["favorites"]["message"], "Add your API key.");
    let mut moebooru = gelbooru("https://yande.re", None, None);
    moebooru.engine = "moebooru".into();
    let access = offline(&moebooru);
    assert_eq!(
        (&access["favorites"], &access["login"]),
        (&Value::Null, &Value::Null)
    );
}

async fn stored_site() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let body = json!({"name": "Rule34", "engine": "gelbooru", "baseUrl": "https://api.rule34.xxx", "username": "4141023", "apiKey": "k", "sessionCookie": "pass_hash=x"});
    create(State(db.clone()), Ok(Json(body))).await.unwrap();
    (dir, db)
}
/// The site as a request would load it now.
async fn fresh(db: &Database) -> Site {
    sites(db).await.unwrap().remove(0)
}
async fn shown(db: &Database) -> Value {
    let mut found = sites(db).await.unwrap();
    known(db, &mut found).await.unwrap();
    found[0].public["access"].clone()
}
async fn change(db: &Database, body: Value) {
    let id = fresh(db).await.id;
    update(State(db.clone()), Path(id), Ok(Json(body)))
        .await
        .unwrap();
}

#[tokio::test]
async fn what_the_site_answers_is_kept_and_what_says_nothing_of_the_account_is_not() {
    let (_dir, db) = stored_site().await;
    let site = fresh(&db).await;
    assert_eq!(shown(&db).await["read"]["state"], "unchecked");
    record(&db, &site, "read", &Ok::<_, Error>(())).await;
    assert_eq!(
        shown(&db).await["read"],
        json!({"state": "ok", "message": null})
    );
    for silent in [
        booru_http::remote(booru_http::OFFLINE),
        booru_http::remote(crate::browser::UNREACHABLE),
        booru_http::remote(booru_http::SEARCH_REFUSED),
        booru_http::remote(booru_http::NOT_FOUND),
        Error::Gone("The site deleted this post.".into()),
        Error::Invalid("Favorites need your account credentials.".into()),
    ] {
        record(&db, &site, "read", &Err::<(), _>(silent)).await;
        assert_eq!(shown(&db).await["read"]["state"], "ok");
    }
    let refused: Result<()> = Err(booru_http::remote("The site refused access."));
    record(&db, &site, "read", &refused).await;
    assert_eq!(
        shown(&db).await["read"],
        json!({"state": "refused", "message": "The site refused access."})
    );
    record(
        &db,
        &site,
        "read",
        &Err::<(), _>(booru_http::remote(booru_engines::NEEDS_KEY)),
    )
    .await;
    assert_eq!(shown(&db).await["read"]["state"], "missing");
    record(&db, &site, "favorites", &Ok::<_, Error>(())).await;
    assert_eq!(shown(&db).await["favorites"]["state"], "ok");
}

#[tokio::test]
async fn a_check_keeps_what_it_learned_and_new_credentials_forget_it() {
    let (_dir, db) = stored_site().await;
    record_check(
        &db,
        &fresh(&db).await,
        &json!({"read": {"state": "ok", "message": null}, "favorites": {"state": "unchecked", "message": "Not checked."}, "login": {"state": "refused", "message": "Sign in again."}}),
    )
    .await;
    let access = shown(&db).await;
    assert_eq!(access["read"]["state"], "ok");
    // A line the check could not check keeps what was known before.
    assert_eq!(access["favorites"]["state"], "unchecked");
    assert_eq!(access["login"]["state"], "refused");
    change(&db, json!({"apiKey": "new"})).await;
    assert_eq!(shown(&db).await["read"]["state"], "unchecked");
    record(&db, &fresh(&db).await, "read", &Ok::<_, Error>(())).await;
    change(&db, json!({"name": "R34"})).await;
    assert_eq!(shown(&db).await["read"]["state"], "ok");
    // A credential known to be missing wins over an older answer.
    change(&db, json!({"sessionCookie": ""})).await;
    record(&db, &fresh(&db).await, "login", &Ok::<_, Error>(())).await;
    assert_eq!(shown(&db).await["login"]["state"], "missing");
}

#[tokio::test]
async fn an_answer_that_arrives_after_new_credentials_is_not_kept() {
    let (_dir, db) = stored_site().await;
    let before = fresh(&db).await;
    change(&db, json!({"apiKey": "new"})).await;
    let late: Result<()> = Err(booru_http::remote("The site refused access."));
    record(&db, &before, "read", &late).await;
    assert_eq!(shown(&db).await["read"]["state"], "unchecked");
}

#[tokio::test]
async fn a_site_that_cannot_be_reached_is_not_checked_rather_than_refused() {
    let site = gelbooru("http://127.0.0.1:1", Some("k"), Some("pass_hash=fake"));
    let access = check(&LOCAL, &site).await;
    assert_eq!(access["read"]["state"], "unchecked");
    assert_eq!(access["read"]["message"], crate::browser::UNREACHABLE);
    assert_eq!(access["login"]["state"], "unchecked");
}

#[tokio::test]
async fn an_explore_search_keeps_what_the_site_said_about_reading() {
    let (base, task) = serve(
        r#"<?xml version="1.0" encoding="UTF-8"?><error>Missing authentication. Go to api.rule34.xxx for more information</error>"#,
        SIGNED_IN,
    )
    .await;
    let (_dir, db) = stored_site().await;
    // The stored site keeps its public address; only this request goes to the local one.
    let mut site = fresh(&db).await;
    site.base = base;
    let search = booru_engines::Search::default();
    let found =
        crate::explore::cached_search(&db, &LOCAL, &site, &search, crate::cache::Keep::Fallback)
            .await;
    task.abort();
    assert!(found.is_err());
    assert_eq!(
        shown(&db).await["read"],
        json!({"state": "missing", "message": booru_engines::NEEDS_KEY})
    );
}
