use super::*;
use axum::{extract::Multipart, routing::post, Json, Router};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;

#[tokio::test]
async fn uploads_png_and_credentials_in_body_not_url() {
    let fields = Arc::new(Mutex::new(Vec::new()));
    let captured = fields.clone();
    let router = Router::new().route("/search", post(move |mut form: Multipart| {
            let fields=captured.clone();
            async move {
                while let Some(field)=form.next_field().await.unwrap() {
                    let name=field.name().unwrap().to_owned();
                    let filename=field.file_name().map(str::to_owned);
                    let content=field.bytes().await.unwrap();
                    fields.lock().await.push((name,filename,content.to_vec()));
                }
                Json(json!({"header":{"status":0,"short_remaining":3,"long_remaining":"99"},"results":[{"header":{"similarity":"96"},"data":{"e621_id":7}}]}))
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = Url::parse(&format!("http://{}/search", listener.local_addr().unwrap())).unwrap();
    assert!(address.query().is_none());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let result = upload(
        &Transport {
            allow_loopback: true,
        },
        address,
        "SAUCENAO",
        Some("fake-key"),
        vec![1, 2, 3],
    )
    .await
    .unwrap();
    assert_eq!(result.matches[0].url, "https://e621.net/posts/7");
    assert_eq!(
        result.quota,
        Quota {
            short: Some(3),
            long: Some(99)
        },
        "SauceNAO's quota is read from the answer, as a number or as text"
    );
    let fields = fields.lock().await;
    assert!(fields
        .iter()
        .any(|(name, _, value)| name == "api_key" && value == b"fake-key"));
    assert!(fields.iter().any(|(name, file, value)| name == "file"
        && file.as_deref() == Some("image.png")
        && value == &[1, 2, 3]));
    drop(fields);
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn missing_key_fails_before_network() {
    let error = search(&Transport::default(), "SAUCENAO", None, vec![1])
        .await
        .unwrap_err();
    assert!(error.to_string().contains("API key"));
}

#[tokio::test]
async fn names_the_exhausted_sauce_limit() {
    let router = Router::new().route(
        "/search",
        post(|body: String| async move {
            let message = if body.contains("daily") {
                "Daily Search Limit Exceeded."
            } else if body.contains("short") {
                "Search limit reached: only 4 searches every 30 seconds."
            } else {
                "Too many failed search attempts."
            };
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"header":{"message":message}})),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = Url::parse(&format!("http://{}/search", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let transport = Transport {
        allow_loopback: true,
    };
    for (image, expected) in [
        (b"daily".to_vec(), SAUCE_DAILY_LIMIT),
        (b"short".to_vec(), SAUCE_SHORT_LIMIT),
        (b"other".to_vec(), REQUEST_LIMIT),
    ] {
        let error = upload(
            &transport,
            address.clone(),
            "SAUCENAO",
            Some("fake-key"),
            image,
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
    task.abort();
    let _ = task.await;
}
