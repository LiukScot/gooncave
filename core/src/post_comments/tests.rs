use super::*;

#[test]
fn e621_comments_keep_dtext_as_markdown_and_skip_hidden_ones() {
    let list = json!([
        {"id": 12, "created_at": "2026-09-28T13:48:14.132-04:00", "score": 3,
         "creator_name": "Obomna", "creator_id": 5, "is_hidden": false,
         "body": "[quote]\"fan\":/users/1 said:\nhi\n[/quote]\n\nsee [spoiler]this[/spoiler]"},
        {"id": 5, "created_at": "2026-09-27T10:00:00.000-04:00", "score": 0,
         "creator_name": "Early", "creator_id": 6, "is_hidden": false, "body": "[b]first[/b]"},
        {"id": 9, "creator_name": "Gone", "is_hidden": true, "body": "removed"}
    ]);
    let out = from_dtext_site(&list, "https://e621.net").unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["author"], "Early");
    assert_eq!(out[0]["body"], "**first**");
    assert_eq!(out[1]["id"], "12");
    assert_eq!(out[1]["score"], 3);
    assert_eq!(
        out[1]["body"],
        "> [fan](https://e621.net/users/1) said:\n> hi\n\nsee ||this||"
    );
}

#[test]
fn danbooru_names_come_from_creator_or_fall_back_to_the_id() {
    let list = json!([
        {"id": 2, "body": "named", "score": 1, "creator": {"name": "Alice"}, "created_at": "2026-01-01T00:00:00Z"},
        {"id": 3, "body": "unnamed", "score": 0, "creator_id": 77, "created_at": "2026-01-02T00:00:00Z"},
        {"id": 4, "body": "deleted", "is_deleted": true}
    ]);
    let out = from_dtext_site(&list, "https://danbooru.donmai.us").unwrap();
    let authors: Vec<_> = out.iter().map(|c| c["author"].as_str().unwrap()).collect();
    assert_eq!(authors, ["Alice", "User #77"]);
}

#[test]
fn an_empty_or_wrapped_list_is_no_comments_and_a_wrong_shape_is_an_error() {
    assert!(from_dtext_site(&json!([]), "https://e621.net")
        .unwrap()
        .is_empty());
    assert!(
        from_dtext_site(&json!({"comments": []}), "https://e621.net")
            .unwrap()
            .is_empty()
    );
    assert!(from_dtext_site(&json!("oops"), "https://e621.net").is_err());
}

#[test]
fn philomena_and_moebooru_and_gelbooru_shapes() {
    let philomena = json!({"total": 1, "comments": [
            {"id": 8, "author": "Anonymous #DAA1", "body": "1000 pots \r\n", "created_at": "2026-04-17T11:34:20Z"}]});
    let out = from_philomena(&philomena).unwrap();
    assert_eq!(out[0]["author"], "Anonymous #DAA1");
    assert_eq!(out[0]["body"], "1000 pots");

    let moebooru = json!([{"id": 4, "creator": "mo", "body": "[b]hi[/b]", "created_at": "2026-02-01T00:00:00Z"}]);
    assert_eq!(
        from_moebooru(&moebooru, "https://yande.re").unwrap()[0]["body"],
        "**hi**"
    );

    let one = json!({"comment": {"id": "7", "creator": "gel", "body": "ok", "created_at": "2026-03-01 10:00:00"}});
    assert_eq!(from_gelbooru(&one).unwrap()[0]["author"], "gel");
    assert!(from_gelbooru(&json!({"@attributes": {"count": 0}}))
        .unwrap()
        .is_empty());
    assert!(from_gelbooru(&json!([])).unwrap().is_empty());
    assert!(from_gelbooru(&json!("Missing authentication.")).is_err());
}

#[tokio::test]
async fn rule34_comments_arrive_as_xml() {
    use axum::{response::IntoResponse, routing::any, Router};
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <comments type="array">
              <comment created_at="2026-03-02 10:00:00" post_id="1" body="second &amp; last" creator="bob" id="9" creator_id="2"/>
              <comment created_at="2026-03-01 10:00:00" post_id="1" body="first" creator="amy" id="7" creator_id="1"/>
            </comments>"#;
    let app = Router::new().fallback(any(move || async move {
        ([("content-type", "text/xml")], xml).into_response()
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let site = Site {
        id: "rule34".into(),
        name: "Rule34".into(),
        engine: "gelbooru".into(),
        base,
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: Value::Null,
    };
    let transport = Transport {
        allow_loopback: true,
    };
    let out = fetch(&transport, &site, "1").await.unwrap();
    server.abort();
    let bodies: Vec<_> = out.iter().map(|c| c["body"].as_str().unwrap()).collect();
    assert_eq!(bodies, ["first", "second & last"]);
    assert_eq!(out[0]["author"], "amy");
}

#[test]
fn an_xml_answer_without_comments_is_empty_and_any_other_page_is_an_error() {
    let empty = gelbooru_xml(r#"<comments type="array"></comments>"#).unwrap();
    assert!(from_gelbooru(&empty).unwrap().is_empty());
    assert!(gelbooru_xml("<html><title>Rule34.xxx CAPTCHA</title></html>").is_err());
}

#[test]
fn only_engines_with_a_comment_api_are_supported() {
    assert!(supported("e621") && supported("philomena") && supported("gelbooru"));
    assert!(!supported("furaffinity") && !supported("sankaku") && !supported("shimmie"));
}
