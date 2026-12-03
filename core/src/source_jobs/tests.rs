use super::*;
use axum::{http::StatusCode, response::IntoResponse, routing::post, Json, Router};
use std::{
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
};

#[tokio::test]
async fn automatic_search_requires_an_enabled_selected_booru() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('active',?1,'Example','e621','https://example.test',1,'E621',1,0,'now','now'),
                ('disabled',?1,'Disabled','danbooru','https://disabled.test',1,'DANBOORU',0,1,'now','now')", [OWNER_ID])?;
            crate::db::write_setting(c,"source_targets", &json!(["WD14","MANUAL","unknown","DANBOORU"]))?;
            assert_eq!(automatic_targets(c)?, json!([]));
            crate::db::write_setting(c,"source_targets", &json!(["E621","active","DANBOORU"]))?;
            assert_eq!(automatic_targets(c)?, json!(["e621"]));
            c.execute("UPDATE user_booru_sites SET enabled=0 WHERE id='active'", [])?;
            assert_eq!(automatic_targets(c)?, json!([]));
            assert_eq!(read_setting(c,"source_targets", &json!([]))?, json!(["E621","active","DANBOORU"]));
            Ok(())
        }).await.unwrap();
}

#[tokio::test]
async fn saved_fluffle_results_are_trusted_by_match_class_and_checked_first() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('e621',?1,'e621','e621','https://e621.net',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            Ok(())
        }).await.unwrap();
    let sites = boorus::sites(&db).await.unwrap();
    let rows = |distance: f64| {
        vec![json!({"status":"COMPLETED","provider":"FLUFFLE","results":[
            {"sourceUrl":"https://e621.net/posts/9","score":100.0,"distance":distance}
        ]})]
    };
    for distance in [0.97, 0.01] {
        assert_eq!(
            trusted_candidates(&rows(distance), &sites).unwrap(),
            vec![(
                "E621".to_string(),
                "https://e621.net/posts/9".to_string(),
                100.0,
                true
            )]
        );
    }
    let sauce = vec![
        json!({"status":"COMPLETED","provider":"SAUCENAO","results":[
            {"sourceUrl":"https://e621.net/posts/9","score":92.0}
        ]}),
    ];
    assert_eq!(
        trusted_candidates(&sauce, &sites).unwrap(),
        vec![(
            "E621".to_string(),
            "https://e621.net/posts/9".to_string(),
            92.0,
            false
        )]
    );
}

#[test]
fn selects_the_most_confident_source_per_site() {
    assert_eq!(
        select_sources(vec![
            ("e621".into(), "https://e621.net/posts/1".into(), 0.0, false),
            (
                "e621".into(),
                "https://e621.net/posts/2".into(),
                91.0,
                false
            ),
            ("e621".into(), "https://e621.net/posts/3".into(), 98.0, true),
            (
                "danbooru".into(),
                "https://danbooru.donmai.us/posts/4".into(),
                100.0,
                false
            ),
        ]),
        vec![
            (
                "danbooru".into(),
                "https://danbooru.donmai.us/posts/4".into(),
                false
            ),
            ("e621".into(), "https://e621.net/posts/3".into(), true),
        ]
    );
}

#[tokio::test]
async fn video_search_uses_an_interior_frame_instead_of_the_title_screen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("clip.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x32:d=0.05",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=64x32:d=1.95",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0",
            "-c:v",
            "mpeg4",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let bytes = media::source_image(&path, MediaKind::Video, Some(2000))
        .await
        .unwrap();
    let preview = directory.path().join("preview.png");
    std::fs::write(&preview, bytes).unwrap();
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(preview)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    assert!(decoded.status.success());
    let pixel = &decoded.stdout[..3];
    assert!(
        pixel[2] > 200 && pixel[0] < 20 && pixel[1] < 20,
        "{pixel:?}"
    );
}

#[tokio::test]
async fn cancels_queued_searches_and_allows_a_fresh_request() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    let guard = db.sources.writes.lock().await;
    let mut queued = Vec::new();
    for _ in 0..MAX_QUEUED_SEARCHES {
        let db = db.clone();
        queued.push(tokio::spawn(
            async move { run(&db, "missing", "FLUFFLE").await },
        ));
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        while db.sources.queue.available_permits() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(run(&db, "missing", "FLUFFLE")
        .await
        .unwrap_err()
        .to_string()
        .contains("Another image search"));
    db.sources
        .cancel
        .send_modify(|generation| *generation = generation.wrapping_add(1));
    for job in queued {
        let error = tokio::time::timeout(Duration::from_secs(1), job)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
    }
    drop(guard);
    assert_eq!(db.sources.queue.available_permits(), MAX_QUEUED_SEARCHES);
    assert!(run(&db, "missing", "FLUFFLE").await.unwrap().is_none());
}

#[tokio::test]
async fn searches_a_scanned_file_and_keeps_good_matches_when_provider_fails() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    assert!(boorus::sites(&db).await.unwrap().is_empty());
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=64x32",
            "-frames:v",
            "1",
        ])
        .arg(db.library().root.join("sample.png"))
        .status()
        .unwrap();
    assert!(status.success());
    crate::library::scan(&db).await.unwrap();
    let id = db
        .call(|c| {
            Ok(c.query_row("SELECT id FROM files LIMIT 1", [], |r| {
                r.get::<_, String>(0)
            })?)
        })
        .await
        .unwrap();
    let fail = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let (failed, count) = (fail.clone(), calls.clone());
    let app=Router::new().route("/search",post(move|| {
            let (fail,calls)=(failed.clone(),count.clone());
            async move {
                calls.fetch_add(1,Ordering::SeqCst);
                if fail.load(Ordering::SeqCst) {return StatusCode::TOO_MANY_REQUESTS.into_response();}
                Json(json!({"results":[{"url":"https://e621.net/posts/7","platform":"e621","match":"exact","distance":0.05}]})).into_response()
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/search", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let transport = Transport {
        allow_loopback: true,
    };
    let result = run_with(&db, &id, "FLUFFLE", &transport, Some(&endpoint))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["status"], "COMPLETED");
    assert_eq!(result["sourceUrl"], "https://e621.net/posts/7");
    assert_eq!(result["score"].as_f64(), Some(100.0));
    fail.store(true, Ordering::SeqCst);
    let error = run_with(&db, &id, "FLUFFLE", &transport, Some(&endpoint))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("request limit"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "uploads must not retry automatically"
    );
    let lookup = id.clone();
    let rows = db
        .call(move |c| source_store::runs(c, &lookup))
        .await
        .unwrap();
    assert_eq!(
        rows.iter().filter(|r| r["status"] == "COMPLETED").count(),
        1
    );
    assert_eq!(rows.iter().filter(|r| r["status"] == "FAILED").count(), 1);
    assert!(!rows.iter().any(|r| r["status"] == "RUNNING"));
    let lookup = id.clone();
    let listed = db
        .call(move |c| {
            let mut files = vec![json!({"id":lookup})];
            source_store::attach_runs(c, &mut files)?;
            Ok(files)
        })
        .await
        .unwrap();
    assert_eq!(listed[0]["providers"]["FLUFFLE"]["status"], "COMPLETED");
    assert_eq!(
        listed[0]["providers"]["FLUFFLE"]["sourceUrl"],
        "https://e621.net/posts/7"
    );
    server.abort();
    let _ = server.await;
    drop(db);
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    assert_eq!(
        db.call(move |c| Ok(source_store::runs(c, &id)?.len()))
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn sauce_limit_pauses_automatic_searches_without_skipping_files() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    for (name, color) in [("first.png", "blue"), ("second.png", "red")] {
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=c={color}:s=64x32"))
            .args(["-frames:v", "1"])
            .arg(db.library().root.join(name))
            .status()
            .unwrap();
        assert!(status.success());
    }
    crate::library::scan(&db).await.unwrap();
    db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('active',?1,'Example','e621','https://example.test',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            c.execute("INSERT INTO provider_credentials (user_id,provider,username,api_key,updated_at) VALUES (?1,'SAUCENAO','user','fake-key','now')", [OWNER_ID])?;
            crate::db::write_setting(c, "source_targets", &json!(["E621"]))?;
            Ok(())
        })
        .await
        .unwrap();
    let limited = Arc::new(AtomicBool::new(true));
    let sauce_calls = Arc::new(AtomicUsize::new(0));
    let (limit, count) = (limited.clone(), sauce_calls.clone());
    let app = Router::new().route(
        "/search",
        post(move |mut form: axum::extract::Multipart| {
            let (limit, count) = (limit.clone(), count.clone());
            async move {
                let mut sauce = false;
                while let Some(field) = form.next_field().await.unwrap() {
                    sauce |= field.name() == Some("api_key");
                }
                if !sauce {
                    return Json(json!({"results":[]})).into_response();
                }
                count.fetch_add(1, Ordering::SeqCst);
                if limit.load(Ordering::SeqCst) {
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({"header":{"message":"Daily Search Limit Exceeded."}})),
                    )
                        .into_response();
                }
                Json(json!({"header":{"status":0},"results":[]})).into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/search", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let transport = Transport {
        allow_loopback: true,
    };
    let completed = |provider: &'static str| {
        db.call(move |c| {
                Ok(c.query_row(
                    "SELECT count(DISTINCT file_id) FROM provider_runs WHERE provider=?1 AND status='COMPLETED'",
                    [provider],
                    |r| r.get::<_, i64>(0),
                )?)
            })
    };
    let pause = |provider: &str, until| {
        db.sources.paused().insert(provider.to_owned(), until);
    };
    let now = tokio::time::Instant::now;
    pause("FLUFFLE", now() + Duration::from_secs(60));
    tick(&db, &transport, Some(&endpoint)).await;
    assert_eq!(
        sauce_calls.load(Ordering::SeqCst),
        0,
        "SauceNAO waits for Fluffle"
    );
    pause("FLUFFLE", now());
    for _ in 0..6 {
        tick(&db, &transport, Some(&endpoint)).await;
    }
    assert_eq!(completed("FLUFFLE").await.unwrap(), 2);
    assert_eq!(
        sauce_calls.load(Ordering::SeqCst),
        1,
        "searches must stop once SauceNAO reports its limit"
    );
    let until = db.sources.paused()["SAUCENAO"];
    assert!(until > now() + Duration::from_secs(30 * 60));
    limited.store(false, Ordering::SeqCst);
    pause("SAUCENAO", now());
    for _ in 0..6 {
        tick(&db, &transport, Some(&endpoint)).await;
    }
    assert_eq!(
        completed("SAUCENAO").await.unwrap(),
        2,
        "every file passed over during the limit gets its SauceNAO search"
    );
    assert_eq!(sauce_calls.load(Ordering::SeqCst), 3);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn the_next_search_of_a_file_follows_the_scheduler() {
    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;
    type Run = (&'static str, i64, Option<&'static str>);
    /// The saved runs with their age in minutes, whether SauceNAO has a key, the minutes
    /// Fluffle is paused for, and the minutes until the next search or the state without one.
    type Case = (
        &'static [Run],
        bool,
        u64,
        std::result::Result<i64, &'static str>,
    );
    const LIMITED: &[Run] = &[
        ("FLUFFLE", 2 * HOUR, None),
        ("SAUCENAO", HOUR, Some(source_remote::SAUCE_DAILY_LIMIT)),
    ];
    let cases: [Case; 11] = [
        (&[], true, 0, Ok(0)),
        (&[], true, 30, Ok(30)),
        (LIMITED, true, 0, Ok(0)),
        (LIMITED, false, 0, Ok(22 * HOUR)),
        (&[("FLUFFLE", HOUR, None)], false, 0, Ok(23 * HOUR)),
        (&[("FLUFFLE", HOUR, None)], true, 0, Ok(0)),
        (&[("FLUFFLE", 25 * HOUR, None)], false, 30, Ok(30)),
        (&[("FLUFFLE", 8 * DAY, None)], false, 0, Err("expired")),
        (
            &[("FLUFFLE", 8 * DAY, Some(source_remote::REQUEST_LIMIT))],
            false,
            0,
            Ok(0),
        ),
        (
            &[
                ("FLUFFLE", 6 * DAY + 12 * HOUR, None),
                ("FLUFFLE", HOUR, None),
            ],
            false,
            0,
            Err("expired"),
        ),
        (
            &[("FLUFFLE", 8 * DAY, None), ("SAUCENAO", HOUR, None)],
            true,
            0,
            Ok(23 * HOUR),
        ),
    ];
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE','now','now')", [OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')", [])?;
            c.execute("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/file.png',1,'now','hash','IMAGE','now','now')", [])?;
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('active',?1,'Example','e621','https://example.test',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            Ok(())
        }).await.unwrap();
    let change = |sql: &'static str| db.call(move |c| Ok(c.execute(sql, [])?));
    let shown = async |id: &'static str| {
        let ready = ready(&db).await;
        db.call(move |c| Ok((next_search(c, id, &ready)?, progress(c, &ready)?)))
            .await
            .unwrap()
    };
    assert_eq!(shown("file").await.0, json!({"state":"off"}));
    db.call(|c| crate::db::write_setting(c, "source_targets", &json!(["E621"])))
        .await
        .unwrap();
    for (number, (runs, keyed, pause, expected)) in cases.into_iter().enumerate() {
        db.call(move |c| {
                c.execute("DELETE FROM provider_runs", [])?;
                c.execute("DELETE FROM provider_credentials", [])?;
                if keyed {
                    c.execute("INSERT INTO provider_credentials (user_id,provider,api_key,updated_at) VALUES (?1,'SAUCENAO','fake-key','now')", [OWNER_ID])?;
                }
                for (index, (provider, age, error)) in runs.iter().enumerate() {
                    c.execute("INSERT INTO provider_runs (id,file_id,provider,status,cached_hit,error,created_at)
                        VALUES (?1,'file',?2,'COMPLETED',0,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now',?4))",
                        rusqlite::params![index.to_string(), provider, error, format!("-{age} minutes")])?;
                }
                Ok(())
            }).await.unwrap();
        db.sources.paused().insert(
            "FLUFFLE".into(),
            tokio::time::Instant::now() + Duration::from_secs(pause * 60),
        );
        let (next, counts) = shown("file").await;
        let failed = i64::from(expected.is_err());
        assert_eq!(
            counts,
            json!({"total":1,"matched":0,"pending":1-failed,"failed":failed}),
            "case {number}"
        );
        match expected {
            Err(state) => assert_eq!(next["state"], state, "case {number}"),
            Ok(minutes) => {
                assert_eq!(next["state"], "scheduled", "case {number}");
                let at = next["at"].as_str().unwrap().to_owned();
                let seconds: f64 = db
                    .call(move |c| {
                        Ok(c.query_row(
                            "SELECT (julianday(?1)-julianday('now'))*86400",
                            [at],
                            |r| r.get(0),
                        )?)
                    })
                    .await
                    .unwrap();
                assert!(
                    (seconds - (minutes * 60) as f64).abs() < 30.0,
                    "case {number}: {next}"
                );
            }
        }
        // The scheduler searches the file now only when the window says it is due. The file
        // does not exist on disk, so a search it starts saves a failed run and asks no site.
        let count = || {
            db.call(|c| {
                Ok(c.query_row("SELECT count(*) FROM provider_runs", [], |r| {
                    r.get::<_, i64>(0)
                })?)
            })
        };
        let before = count().await.unwrap();
        tick(&db, &Transport::default(), None).await;
        assert_eq!(
            count().await.unwrap() > before,
            expected == Ok(0),
            "case {number}"
        );
    }
    let found = json!({"total":1,"matched":1,"pending":0,"failed":0});
    change("INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,source_url,created_at,updated_at)
            VALUES ('file','tag','tag','general','E621','https://example.test/posts/1','now','now')").await.unwrap();
    assert_eq!(shown("file").await, (json!({"state":"found"}), found));
    change("UPDATE user_booru_sites SET enabled=0")
        .await
        .unwrap();
    let (next, counts) = shown("file").await;
    assert_eq!(next, json!({"state":"off"}));
    assert_eq!(counts["matched"], 0, "a disabled site is not a target");
    change("UPDATE user_booru_sites SET enabled=1")
        .await
        .unwrap();
    change("DELETE FROM file_tags").await.unwrap();
    change("UPDATE files SET location_type='REMOTE'")
        .await
        .unwrap();
    let (next, counts) = shown("file").await;
    assert_eq!(next, json!({"state":"away"}));
    assert_eq!(counts["total"], 0);
    change("UPDATE provider_runs SET status='RUNNING'")
        .await
        .unwrap();
    assert_eq!(shown("file").await.0, json!({"state":"running"}));
    assert_eq!(shown("missing").await.0, Value::Null);
}

/// The (provider, created_at) index makes SQLite read every run of a provider for each file:
/// seconds on a large library.
#[tokio::test]
async fn the_next_search_reads_only_the_runs_of_its_file() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    let sql = format!(
        "EXPLAIN QUERY PLAN SELECT {},(SELECT p.key FROM json_each(?3) p WHERE {}) FROM files f",
        next_due(),
        due("p.key", "'now'")
    );
    let searches = db
        .call(move |c| {
            let mut plan = c.prepare(&sql)?;
            let steps = plan
                .query_map(rusqlite::params![1, 2, "{}", "[]"], |r| {
                    r.get::<_, String>("detail")
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(steps
                .into_iter()
                .filter(|step| step.contains("idx_provider_runs"))
                .collect::<Vec<_>>())
        })
        .await
        .unwrap();
    assert!(!searches.is_empty());
    assert!(
        searches.iter().all(|step| step.contains("file_id=?")),
        "{searches:?}"
    );
}

#[tokio::test]
async fn a_restarted_server_clears_the_pauses() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.sources.paused().insert(
        "FLUFFLE".into(),
        tokio::time::Instant::now() + Duration::from_secs(3600),
    );
    let watching = tokio::spawn(watch(db.clone()));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !db.sources.paused().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the restart kept the pause");
    watching.abort();
    let _ = watching.await;
}
