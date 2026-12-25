use super::*;
use crate::http::{Frontend, Server};
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use std::sync::Arc;
use tower::ServiceExt;

async fn request(server: &Server, method: &str, path: &str, body: Value) -> (u16, Value) {
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", server.origin.trim_start_matches("http://"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn a_file_on_another_device_refreshes_its_tags_and_asks_for_the_picture_only_to_check_one() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')",[])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('remote','folder','REMOTE','/fixture/image.png',1,{NOW},'digest','IMAGE',{NOW},{NOW})"),[])?;
            Ok(())
        })
        .await
        .unwrap();
    let server = Server::bind(db.clone(), 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    // Nothing to compare with the picture: the update needs no download.
    let (status, value) = request(&server, "POST", "/files/remote/tags/refresh", Value::Null).await;
    assert_eq!((status, &value["updated"]), (200, &json!(0)), "{value}");

    // A Fluffle match is checked against the picture before its tags are copied.
    db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('e621',?1,'e621','e621','https://e621.net',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            c.execute(&format!("INSERT INTO provider_runs (id,file_id,provider,status,cached_hit,results,created_at) VALUES ('run','remote','FLUFFLE','COMPLETED',0,?1,{NOW})"),
                [json!([{"sourceUrl":"https://e621.net/posts/9","score":100.0,"distance":0.01}]).to_string()])?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, value) = request(&server, "POST", "/files/remote/tags/refresh", Value::Null).await;
    assert_eq!(status, 400, "{value}");
    assert!(
        value["error"].as_str().unwrap().contains("Keep on device"),
        "{value}"
    );
    let (status, _) = request(&server, "POST", "/files/missing/tags/refresh", Value::Null).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn credentials_are_private_and_source_settings_persist() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("library");
    let data = directory.path().join("data");
    let db = Database::open(&data, &root).unwrap();
    let server = Server::bind(db, 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    let (status, value) = request(
        &server,
        "PUT",
        "/credentials",
        json!({"provider":"SAUCENAO","apiKey":"fake-test-key"}),
    )
    .await;
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["credential"]["hasApiKey"], true);
    assert!(!value.to_string().contains("fake-test-key"));
    let (status, value) = request(
        &server,
        "PUT",
        "/sources/settings",
        json!({"targets":["e621"],"display":["e621"],"displayInitialized":true}),
    )
    .await;
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["settings"]["targets"], json!(["e621"]));
    assert!(value["settings"].get("display").is_none());
    assert_eq!(
        request(&server, "PUT", "/sources/settings", json!({"targets":[1]}))
            .await
            .0,
        400
    );
    assert_eq!(
        request(
            &server,
            "PUT",
            "/sources/settings",
            json!({"targets":["WD14"]})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        request(
            &server,
            "PUT",
            "/credentials",
            json!({"provider":"SAUCENAO","apiKey":"bad\nkey"})
        )
        .await
        .0,
        400
    );
    let (status, _) = request(
        &server,
        "PUT",
        "/sources/settings",
        json!({"automatic":"yes"}),
    )
    .await;
    assert_eq!(status, 400);
    let (status, _) = request(
        &server,
        "PUT",
        "/sources/settings",
        json!({"automatic":false}),
    )
    .await;
    assert_eq!(status, 200);
    drop(server);
    let db = Database::open(&data, &root).unwrap();
    let server = Server::bind(db, 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    let (_, value) = request(&server, "GET", "/credentials", Value::Null).await;
    assert_eq!(value["credentials"][0]["hasApiKey"], true);
    assert!(!value.to_string().contains("fake-test-key"));
    let (_, value) = request(&server, "GET", "/sources", Value::Null).await;
    assert_eq!(value["settings"]["targets"], json!(["e621"]));
    assert_eq!(value["settings"]["automatic"], false);
    assert_eq!(value["progress"]["total"], 0);
    let (status, reply) = request(&server, "POST", "/sources/search-again", Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(reply["progress"]["queued"], 0);
}

#[tokio::test]
async fn all_five_source_tagged_files_are_searchable_and_only_selected_targets_count() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')",[])?;
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at) VALUES ('site',?1,'e621','e621','https://e621.net',1,'E621',1,0,{NOW},{NOW})"),[OWNER_ID])?;
            for index in 0..5 {
                let id=format!("file-{index}");
                c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES (?1,'folder','LOCAL',?2,1,{NOW},?1,'IMAGE',{NOW},{NOW})"),params![id,format!("/fixture/{index}.png")])?;
                c.execute(&format!("INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,source_url,created_at,updated_at) VALUES (?1,'test_artist','test_artist','artist','E621',?2,{NOW},{NOW})"),params![id,format!("https://e621.net/posts/{index}")])?;
            }
            Ok(())
        }).await.unwrap();
    let server = Server::bind(db, 0, Frontend::Embedded(Arc::new(|_| None)))
        .await
        .unwrap();
    let (status, files) = request(&server, "GET", "/files?tags=test_artist", Value::Null).await;
    assert_eq!(status, 200, "{files}");
    assert_eq!(files["total"], 5);
    assert_eq!(files["files"].as_array().unwrap().len(), 5);
    let (_, sources) = request(&server, "GET", "/sources", Value::Null).await;
    assert!(sources["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|site| site["key"] == "e621" && site.get("count").is_none()));
    assert_eq!(sources["progress"]["matched"], 5);
    assert_eq!(sources["settings"]["automatic"], false);
    let (_, sources) = request(
        &server,
        "PUT",
        "/sources/settings",
        json!({"targets":["e621"]}),
    )
    .await;
    assert_eq!(sources["settings"]["targets"], json!(["e621"]));
    let (_, sources) = request(&server, "GET", "/sources", Value::Null).await;
    assert_eq!(sources["progress"]["matched"], 5);
    assert_eq!(sources["settings"]["automatic"], false);
    for automatic in [false, true] {
        let (status, saved) = request(
            &server,
            "PUT",
            "/sources/settings",
            json!({"automatic":automatic, "targets":[]}),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(saved["settings"]["automatic"], automatic);
        let (_, updated) = request(&server, "GET", "/sources", Value::Null).await;
        assert_eq!(updated["progress"]["matched"], 5);
    }
    let (_, sources) = request(
        &server,
        "PUT",
        "/sources/settings",
        json!({"targets":["danbooru"]}),
    )
    .await;
    assert_eq!(sources["settings"]["targets"], json!(["danbooru"]));
    let (_, sources) = request(&server, "GET", "/sources", Value::Null).await;
    assert_eq!(sources["progress"]["matched"], 0);
    let (status, body) = request(
        &server,
        "POST",
        "/files/file-0/providers/saucenao",
        Value::Null,
    )
    .await;
    assert_eq!(status, 501, "{body}");
    assert!(body["error"].as_str().unwrap().contains("API key"));
}
