use super::*;
use axum::{routing::post, Json, Router};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

#[tokio::test]
async fn favorites_the_best_trusted_match_once_and_only_when_the_site_opts_in() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let posted = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let (seen, count) = (posted.clone(), calls.clone());
    let app = Router::new().route(
        "/favorites.json",
        post(move |body: String| async move {
            count.fetch_add(1, Ordering::SeqCst);
            seen.lock().unwrap().push(body);
            Json(json!({}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let seeded = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,0,{NOW},{NOW})"),params![OWNER_ID,seeded])?;
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')", [])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/file.png',1,{NOW},'file','IMAGE',{NOW},{NOW})"),[])?;
            // Post 9 scores highest but under Fluffle's threshold; post 7 is the best trusted match.
            for (id, provider, results) in [
                ("fluffle", "FLUFFLE", json!([{"sourceUrl":format!("{seeded}/posts/9"),"score":94.0}])),
                // Exact by Fluffle's own label, but no tags were copied from it, so its picture was
                // never confirmed: it must not win with its 100.
                ("fluffle-far", "FLUFFLE", json!([{"sourceUrl":format!("{seeded}/posts/11"),"score":100.0,"distance":0.97}])),
                ("saucenao", "SAUCENAO", json!([{"sourceUrl":format!("{seeded}/posts/5"),"score":90.5},{"sourceUrl":format!("{seeded}/posts/7"),"score":91.0}])),
            ] {
                c.execute(&format!("INSERT INTO provider_runs (id,file_id,provider,status,cached_hit,results,created_at) VALUES (?1,'file',?2,'COMPLETED',0,?3,{NOW})"),params![id,provider,results.to_string()])?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let file = db
        .call(|c| source_store::file(c, "file"))
        .await
        .unwrap()
        .unwrap();
    let t = Transport {
        allow_loopback: true,
    };
    // boorus::sites refuses loopback addresses, so read the fixture site directly.
    let sites = || async { vec![boorus::site(&db, "fixture".into()).await.unwrap().unwrap()] };
    assert_eq!(
        favorite_best(&db, &t, &file, &sites().await).await.unwrap(),
        None
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    db.call(|c| {
        c.execute("UPDATE user_booru_sites SET site_auto_fav_enabled=1", [])?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(
        favorite_best(&db, &t, &file, &sites().await).await.unwrap(),
        Some(("fixture".into(), "7".into()))
    );
    assert_eq!(
        favorite_best(&db, &t, &file, &sites().await).await.unwrap(),
        None
    );
    server.abort();
    assert_eq!(*posted.lock().unwrap(), ["post_id=7"]);
    let saved = db
            .call(|c| {
                Ok(c.query_row("SELECT file_path,source_url FROM favorite_items WHERE provider='fixture' AND remote_id='7'", [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?)
            })
            .await
            .unwrap();
    assert_eq!(
        saved,
        ("/fixture/file.png".into(), format!("{base}/posts/7"))
    );
}

#[tokio::test]
async fn never_favorites_a_post_the_person_unfavorited() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let app = Router::new().route(
        "/favorites.json",
        post(move || async move {
            count.fetch_add(1, Ordering::SeqCst);
            Json(json!({}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let seeded = base.clone();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,is_preset,enabled,sort_order,site_auto_fav_enabled,created_at,updated_at) VALUES ('fixture',?1,'Fixture','e621',?2,'fake-user','fake-key',0,1,0,1,{NOW},{NOW})"),params![OWNER_ID,seeded])?;
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')", [])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/file.png',1,{NOW},'file','IMAGE',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO provider_runs (id,file_id,provider,status,cached_hit,results,created_at) VALUES ('run','file','SAUCENAO','COMPLETED',0,?1,{NOW})"),[json!([{"sourceUrl":format!("{seeded}/posts/7"),"score":95.0}]).to_string()])?;
            crate::favorites::decline(c, "fixture", "7", true)
        })
        .await
        .unwrap();
    let file = db
        .call(|c| source_store::file(c, "file"))
        .await
        .unwrap()
        .unwrap();
    let sites = vec![boorus::site(&db, "fixture".into()).await.unwrap().unwrap()];
    let t = Transport {
        allow_loopback: true,
    };
    assert_eq!(favorite_best(&db, &t, &file, &sites).await.unwrap(), None);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // The removal comes while the favorite waits for its turn.
    db.call(|c| crate::favorites::decline(c, "fixture", "7", false))
        .await
        .unwrap();
    let turn = db.favorites.writes.lock().await;
    let mut waiting = Box::pin(favorite_best(&db, &t, &file, &sites));
    // More database calls than it makes before it waits: each lets its last one finish.
    for _ in 0..20 {
        tokio::select! {
            biased;
            result = &mut waiting => panic!("it did not wait: {result:?}"),
            done = db.call(|_| Ok(())) => done.unwrap(),
        }
    }
    db.call(|c| crate::favorites::decline(c, "fixture", "7", true))
        .await
        .unwrap();
    drop(turn);
    assert_eq!(waiting.await.unwrap(), None);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // Favoriting it by hand lifts the block.
    db.call(|c| crate::favorites::decline(c, "fixture", "7", false))
        .await
        .unwrap();
    assert_eq!(
        favorite_best(&db, &t, &file, &sites).await.unwrap(),
        Some(("fixture".into(), "7".into()))
    );
    server.abort();
}
