use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use std::process::Command;
use tower::ServiceExt;

async fn call(db: &Database, method: &str, path: &str, body: Value) -> (u16, Value) {
    let response = routes()
        .merge(duplicates::routes())
        .with_state(db.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn open() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    (dir, db)
}

fn picture(path: &Path, source: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            source,
            "-frames:v",
            "1",
            "-y",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

async fn add_site(db: &Database, id: &str) {
    let id = id.to_owned();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,enabled,sort_order,created_at,updated_at)
                VALUES (?1,?2,?1,'e621','https://' || ?1 || '.example.org',0,1,0,{now},{now})", now = library::NOW), params![id, OWNER_ID])?;
            Ok(())
        }).await.unwrap();
}

async fn preview_and_confirm(db: &Database) -> Value {
    let (status, preview) = call(
        db,
        "POST",
        "/duplicates/policy/preview",
        json!({"style": "favorite_all"}),
    )
    .await;
    assert_eq!(status, 200, "{preview}");
    let (status, body) = call(
        db,
        "POST",
        "/duplicates/policy/confirm",
        json!({"previewId": preview["id"]}),
    )
    .await;
    assert_eq!((status, body), (200, json!({"status": "queued"})));
    preview
}

async fn latest_apply(db: &Database) -> Value {
    call(db, "GET", "/duplicates/policy/status", json!({}))
        .await
        .1["latestRun"]
        .clone()
}

#[tokio::test]
async fn a_copy_added_after_its_larger_twin_was_trashed_is_not_deleted() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("twin.bmp"), "testsrc=s=160x120");
    library::scan(&db).await.unwrap();
    db.call(|c| {
        c.execute(
            &format!(
                "INSERT INTO trash (sha256, trashed_at) SELECT sha256, {} FROM files",
                library::NOW
            ),
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    // The same picture without the extra bytes, as a video re-saved without its audio.
    picture(&root.join("again.png"), "testsrc=s=160x120");
    library::scan(&db).await.unwrap();

    let preview = preview_and_confirm(&db).await;
    process(&db).await.unwrap();
    assert!(
        root.join("again.png").exists(),
        "the copy in the trash cannot be the one that stays: {preview}"
    );
}

#[tokio::test]
async fn turning_the_policy_off_before_the_worker_runs_deletes_nothing() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("copy.png"), "testsrc=s=160x120");
    picture(&root.join("copy.bmp"), "testsrc=s=160x120");
    library::scan(&db).await.unwrap();

    let preview = preview_and_confirm(&db).await;
    let (status, _) = call(
        &db,
        "PUT",
        "/duplicates/settings",
        json!({"enabled": false}),
    )
    .await;
    assert_eq!(status, 200);
    process(&db).await.unwrap();
    assert!(
        root.join("copy.png").exists() && root.join("copy.bmp").exists(),
        "a policy turned off deletes no copy: {preview}"
    );
    assert_eq!(settings(&db).await.unwrap()["enabled"], false);
}

#[tokio::test]
async fn copies_stack_and_a_confirmed_policy_keeps_one_file_with_its_favorites() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("copy.png"), "testsrc=s=160x120");
    picture(&root.join("copy.bmp"), "testsrc=s=160x120");
    picture(&root.join("other.png"), "color=c=red:s=160x120");
    picture(&root.join("larger.png"), "testsrc=s=320x240");
    library::scan(&db).await.unwrap();

    let (status, started) = call(&db, "POST", "/duplicates/scan/start", json!({})).await;
    assert_eq!((status, started["status"].as_str()), (200, Some("started")));
    let scan = loop {
        let (_, state) = call(&db, "GET", "/duplicates/scan/status", json!({})).await;
        if state["status"] != "running" {
            break state;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(scan["status"], "done", "{scan}");
    let groups = scan["result"]["groups"].as_array().unwrap();
    assert_eq!(
        groups.len(),
        1,
        "only same-size visual copies form a group: {scan}"
    );
    let mut names: Vec<String> = groups[0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| base_name(f["path"].as_str().unwrap()))
        .collect();
    names.sort();
    assert_eq!(names, ["copy.bmp", "copy.png"]);

    // The bitmap is the larger copy, so it stays; the favorite of the PNG moves onto it.
    let png = root.join("copy.png").to_string_lossy().into_owned();
    db.call(move |c| {
            c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','8',?2,{now},{now})", now = library::NOW), params![OWNER_ID, png])?;
            Ok(())
        }).await.unwrap();
    // The PNG entered the Gallery first; the kept bitmap must take its place, not stay on top.
    db.call(|c| {
        c.execute(
            "UPDATE files SET gallery_at = '2020-01-01T00:00:00.000Z' WHERE path LIKE '%copy.png'",
            [],
        )?;
        c.execute(
            "UPDATE files SET gallery_at = '2025-01-01T00:00:00.000Z' WHERE path LIKE '%copy.bmp'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let preview = preview_and_confirm(&db).await;
    let kinds: Vec<&str> = preview["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["reuse_file", "reuse_file", "delete_file"]);
    assert!(root.join("copy.png").exists(), "a preview changes nothing");

    process(&db).await.unwrap();
    let run = latest_apply(&db).await;
    assert_eq!(
        (run["status"].as_str(), run["reason"].as_str()),
        (Some("completed"), Some(CONFIRMATION_REASON)),
        "{run}"
    );
    assert_eq!(run["counts"]["deleted"], 1);
    assert!(!root.join("copy.png").exists() && root.join("copy.bmp").exists());
    let favorite: String = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT file_path FROM favorite_items WHERE remote_id='8'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert!(favorite.ends_with("copy.bmp"));
    let place: String = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT gallery_at FROM files WHERE path LIKE '%copy.bmp'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(
        place, "2020-01-01T00:00:00.000Z",
        "the merge moved the picture in the Gallery"
    );
    // The removed copy is gone for good: nothing to restore, and its synced record cannot
    // bring it back as a file with no original.
    let ghost = db
        .call(|c| {
            let sha: String = c.query_row("SELECT sha256 FROM trash", [], |r| r.get(0))?;
            Ok((
                crate::originals::purged(c, &sha)?,
                crate::originals::add_remote(
                    c,
                    &sha,
                    &json!({"mediaType": "IMAGE", "sizeBytes": 1}),
                )?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(ghost, (true, false));

    // A copy added later is resolved by the automatic run the library scan requests.
    picture(&root.join("again.png"), "testsrc=s=160x120");
    library::scan(&db).await.unwrap();
    assert!(
        call(&db, "GET", "/duplicates/policy/status", json!({}))
            .await
            .1["queued"]
            == true
    );
    process(&db).await.unwrap();
    let run = latest_apply(&db).await;
    assert_eq!(run["reason"], "automatic:local-library-changed", "{run}");
    assert!(!root.join("again.png").exists());
    assert!(root.join("other.png").exists() && root.join("larger.png").exists());
}

#[tokio::test]
async fn a_group_whose_kept_file_is_gone_or_trashed_since_the_preview_deletes_nothing() {
    for change in ["trashed", "forgotten", "missing", "a directory"] {
        let (_dir, db) = open();
        let root = db.library().root.clone();
        picture(&root.join("copy.png"), "testsrc=s=160x120");
        picture(&root.join("copy.bmp"), "testsrc=s=160x120");
        library::scan(&db).await.unwrap();
        let preview = preview_and_confirm(&db).await;
        assert_eq!(preview["counts"]["deleted"], 1, "{preview}");
        // The bitmap is the copy the preview keeps.
        match change {
                "trashed" => db.call(|c| {
                    c.execute(&format!("INSERT INTO trash (sha256, trashed_at) SELECT sha256, {} FROM files WHERE path LIKE '%copy.bmp'", library::NOW), [])?;
                    Ok(())
                }).await.unwrap(),
                "forgotten" => db.call(|c| {
                    c.execute("DELETE FROM files WHERE path LIKE '%copy.bmp'", [])?;
                    Ok(())
                }).await.unwrap(),
                _ => {
                    std::fs::remove_file(root.join("copy.bmp")).unwrap();
                    if change == "a directory" {
                        std::fs::create_dir(root.join("copy.bmp")).unwrap();
                    }
                }
            }
        process(&db).await.unwrap();
        assert!(
            root.join("copy.png").exists(),
            "{change}: the last copy was deleted"
        );
    }
}

#[tokio::test]
async fn a_removed_favorite_is_not_planned_or_added_back() {
    let (_dir, db) = open();
    let root = db.library().root.clone();
    picture(&root.join("copy.png"), "testsrc=s=160x120");
    picture(&root.join("copy.bmp"), "testsrc=s=160x120");
    library::scan(&db).await.unwrap();
    add_site(&db, "first").await;
    db.call(|c| {
            let results = json!([7, 8].map(|id| json!({"sourceUrl": format!("https://first.example.org/posts/{id}"), "score": 99.0})));
            c.execute(&format!("INSERT INTO provider_runs (id, file_id, provider, status, cached_hit, results, created_at)
                SELECT 'run', id, 'SAUCENAO', 'COMPLETED', 0, ?1, {} FROM files WHERE path LIKE '%copy.bmp'", library::NOW), [results.to_string()])?;
            crate::favorites::decline(c, "first", "7", true)
        })
        .await
        .unwrap();
    let preview = preview_and_confirm(&db).await;
    let added: Vec<_> = preview["actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["kind"] == "add_favorite")
        .map(|a| a["remoteId"].as_str().unwrap())
        .collect();
    assert_eq!(added, ["8"], "{preview}");

    // Removed after the preview: the run must not reach the site.
    for kind in ["add_favorite", "confirm_favorite"] {
        let error = act(
            &db,
            kind,
            Some("first".into()),
            Some("7".into()),
            None,
            Some("/library/copy.bmp".into()),
            None,
        )
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("This favorite was removed"),
            "{kind}: {error}"
        );
    }

    // Its only allowed match was removed, so the favorite on the other site must stay.
    add_site(&db, "second").await;
    let path = root.join("copy.png").to_string_lossy().into_owned();
    let insert = format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,?2,?3,?4,{now},{now})", now = library::NOW);
    let (favorite, copy) = (insert.clone(), path.clone());
    db.call(move |c| {
        crate::favorites::decline(c, "first", "8", true)?;
        c.execute(&favorite, params![OWNER_ID, "second", "9", copy])?;
        Ok(())
    })
    .await
    .unwrap();
    let (_, preview) = call(
        &db,
        "POST",
        "/duplicates/policy/preview",
        json!({"style": "preferred_only", "preferredProviders": ["first"]}),
    )
    .await;
    let kinds: Vec<_> = preview["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["attention"], "{preview}");

    // The file of post 7 could not be deleted, so its link stays. The file must not replace
    // its copy, which removing the favorite again would leave as the only one.
    let file = path.clone();
    db.call(move |c| {
        c.execute(&insert, params![OWNER_ID, "first", "7", path])?;
        Ok(())
    })
    .await
    .unwrap();
    let preview = async || {
        let body = json!({"style": "favorite_all", "preferredProviders": []});
        call(&db, "POST", "/duplicates/policy/preview", body)
            .await
            .1["actions"]
            .clone()
    };
    assert_eq!(preview().await, json!([]));
    let lookup = file.clone();
    let id: String = db
        .call(move |c| {
            Ok(
                c.query_row("SELECT id FROM files WHERE path = ?1", [lookup], |r| {
                    r.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(kept_path(&db, id.clone()).await.unwrap(), None);
    let relink = act(
        &db,
        "reuse_file",
        Some("first".into()),
        Some("7".into()),
        None,
        Some("/library/copy.bmp".into()),
        None,
    );
    assert!(relink.await.is_err());

    // It is a favorite like any other once the person favorites it again.
    db.call(|c| crate::favorites::decline(c, "first", "7", false))
        .await
        .unwrap();
    assert_eq!(kept_path(&db, id).await.unwrap(), Some(file));
    assert_ne!(preview().await, json!([]));
}

#[tokio::test]
async fn a_file_added_before_its_upload_broke_off_requests_a_run() {
    let (dir, db) = open();
    library::scan(&db).await.unwrap();
    let folder: String = db
        .call(|c| {
            write_setting(
                c,
                SETTINGS_KEY,
                &json!({"enabled": true, "style": "favorite_all", "preferredProviders": []}),
            )?;
            c.execute("DELETE FROM duplicate_policy_requests", [])?;
            Ok(c.query_row("SELECT id FROM library_folders", [], |r| r.get(0))?)
        })
        .await
        .unwrap();
    let source = dir.path().join("source.png");
    picture(&source, "testsrc=s=160x120");
    let part = |name: &str| {
        format!(
            "--cut\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
        )
    };
    let mut body = part("whole.png").into_bytes();
    body.extend(std::fs::read(&source).unwrap());
    body.extend(format!("\r\n{}half", part("half.png")).into_bytes());
    let response = crate::files::routes()
        .with_state(db.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/folders/{folder}/uploads"))
                .header("content-type", "multipart/form-data; boundary=cut")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert!(db.library().root.join("whole.png").exists());
    assert!(!db.library().root.join("half.png").exists());
    let reasons: String = db
        .call(|c| {
            Ok(
                c.query_row("SELECT reasons FROM duplicate_policy_requests", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert!(reasons.contains("local-library-changed"), "{reasons}");
}

#[tokio::test]
async fn preview_is_non_mutating_and_an_applied_preview_cannot_be_replayed() {
    let (_dir, db) = open();
    let (_, before) = call(&db, "GET", "/duplicates/settings", json!({})).await;
    assert_eq!(
        before,
        json!({"enabled": false, "style": null, "preferredProviders": []})
    );
    let (status, preview) = call(
        &db,
        "POST",
        "/duplicates/policy/preview",
        json!({"style": "favorite_all", "preferredProviders": []}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        (
            preview["kind"].as_str(),
            preview["status"].as_str(),
            preview["totalGroups"].as_i64()
        ),
        (Some("preview"), Some("ready"), Some(0))
    );
    assert_eq!(
        call(&db, "GET", "/duplicates/settings", json!({})).await.1["enabled"],
        false
    );

    call(
        &db,
        "POST",
        "/duplicates/policy/confirm",
        json!({"previewId": preview["id"]}),
    )
    .await;
    let settings = call(&db, "GET", "/duplicates/settings", json!({})).await.1;
    assert_eq!(
        (settings["enabled"].as_bool(), settings["style"].as_str()),
        (Some(true), Some("favorite_all"))
    );
    let (_, queued) = call(&db, "GET", "/duplicates/policy/status", json!({})).await;
    assert_eq!(queued, json!({"latestRun": null, "queued": true}));

    process(&db).await.unwrap();
    let (_, status) = call(&db, "GET", "/duplicates/policy/status", json!({})).await;
    assert_eq!(status["queued"], false);
    assert_eq!(
        (
            status["latestRun"]["kind"].as_str(),
            status["latestRun"]["status"].as_str()
        ),
        (Some("apply"), Some("completed"))
    );

    let (status, again) = call(
        &db,
        "POST",
        "/duplicates/policy/confirm",
        json!({"previewId": preview["id"]}),
    )
    .await;
    assert_eq!(
        (status, again["error"].as_str()),
        (409, Some("Preview is no longer available"))
    );

    // Automatic triggers merge into one request and plan from the saved policy.
    db.call(|c| {
        request(c, "provider-post-changed")?;
        request(c, "local-library-changed")
    })
    .await
    .unwrap();
    let reasons: String = db
        .call(|c| {
            Ok(
                c.query_row("SELECT reasons FROM duplicate_policy_requests", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(
        reasons,
        r#"["local-library-changed","provider-post-changed"]"#
    );
    process(&db).await.unwrap();
    assert_eq!(
        latest_apply(&db).await["reason"],
        "automatic:local-library-changed,provider-post-changed"
    );
}

#[tokio::test]
async fn a_trigger_merged_into_a_confirmation_still_gets_its_own_plan() {
    let (_dir, db) = open();
    preview_and_confirm(&db).await;
    db.call(|c| request(c, "local-library-changed"))
        .await
        .unwrap();
    process(&db).await.unwrap();
    assert_eq!(
        latest_apply(&db).await["reason"],
        "automatic:local-library-changed"
    );
}

#[tokio::test]
async fn requests_are_dropped_while_the_policy_is_disabled() {
    let (_dir, db) = open();
    db.call(|c| request(c, "local-library-changed"))
        .await
        .unwrap();
    process(&db).await.unwrap();
    assert_eq!(
        call(&db, "GET", "/duplicates/policy/status", json!({}))
            .await
            .1,
        json!({"latestRun": null, "queued": false})
    );
}

#[tokio::test]
async fn a_request_renewed_at_once_is_not_the_one_read_before() {
    let (_dir, db) = open();
    let read = db
        .call(|c| {
            request_run(c, "local-library-changed", None)?;
            let read: String = c.query_row(
                "SELECT requested_at FROM duplicate_policy_requests",
                [],
                |r| r.get(0),
            )?;
            request_run(c, "local-library-changed", None)?;
            c.execute(
                "DELETE FROM duplicate_policy_requests WHERE requested_at = ?1",
                [&read],
            )?;
            Ok(
                c.query_row("SELECT COUNT(*) FROM duplicate_policy_requests", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(read, 1);
}

#[tokio::test]
async fn confirm_waits_for_the_apply_run_in_progress() {
    let (_dir, db) = open();
    let (_, preview) = call(
        &db,
        "POST",
        "/duplicates/policy/preview",
        json!({"style": "favorite_all"}),
    )
    .await;
    db.call(|c| {
        create_run(
            c,
            "apply",
            &Policy {
                style: "favorite_all".into(),
                preferred: vec![],
            },
            "test-active-run",
        )
        .map(|_| ())
    })
    .await
    .unwrap();
    let (status, _) = call(
        &db,
        "POST",
        "/duplicates/policy/confirm",
        json!({"previewId": preview["id"]}),
    )
    .await;
    assert_eq!(status, 200);
    process(&db).await.unwrap();
    assert_eq!(
        call(&db, "GET", "/duplicates/policy/status", json!({}))
            .await
            .1["queued"],
        true
    );
    let (status, missing) = call(
        &db,
        "POST",
        "/duplicates/policy/confirm",
        json!({"previewId": "00000000-0000-4000-8000-000000000000"}),
    )
    .await;
    assert_eq!(
        (status, missing["error"].as_str()),
        (409, Some("Preview is no longer available"))
    );
}

#[tokio::test]
async fn settings_can_only_be_disabled_and_previews_need_configured_providers() {
    let (_dir, db) = open();
    add_site(&db, "first").await;
    add_site(&db, "second").await;
    let preview = |body: Value| {
        let db = db.clone();
        async move {
            call(&db, "POST", "/duplicates/policy/preview", body)
                .await
                .0
        }
    };
    assert_eq!(
        preview(json!({"style": "preferred_only", "preferredProviders": []})).await,
        400
    );
    assert_eq!(
        preview(json!({"style": "preferred_only", "preferredProviders": ["first", "first"]})).await,
        400
    );
    assert_eq!(
        preview(json!({"style": "preferred_only", "preferredProviders": ["elsewhere"]})).await,
        400
    );
    assert_eq!(preview(json!({"style": "everything"})).await, 400);
    assert_eq!(
        preview(json!({"style": "preferred_only", "preferredProviders": ["second", "first"]}))
            .await,
        200
    );

    for body in [
        json!({"enabled": true}),
        json!({"enabled": false, "style": "favorite_all"}),
        json!({}),
    ] {
        assert_eq!(call(&db, "PUT", "/duplicates/settings", body).await.0, 400);
    }
    db.call(|c| write_setting(c, SETTINGS_KEY, &json!({"enabled": true, "style": "preferred_only", "preferredProviders": ["first", "gone"]}))).await.unwrap();
    assert_eq!(
        call(&db, "GET", "/duplicates/settings", json!({})).await.1["preferredProviders"],
        json!(["first"])
    );
    let (status, off) = call(
        &db,
        "PUT",
        "/duplicates/settings",
        json!({"enabled": false}),
    )
    .await;
    assert_eq!(
        (status, off),
        (
            200,
            json!({"enabled": false, "style": "preferred_only", "preferredProviders": ["first"]})
        )
    );
}

#[tokio::test]
async fn actions_keep_their_safety_order() {
    let (_dir, db) = open();
    let messages = db
        .call(|c| {
            let run = create_run(
                c,
                "preview",
                &Policy {
                    style: "preferred_only".into(),
                    preferred: vec!["e621".into()],
                },
                "test",
            )?;
            let action = |kind, message: &str| Planned {
                group: "group".into(),
                kind,
                provider: None,
                remote_id: None,
                file_id: None,
                file_name: None,
                message: message.into(),
            };
            add_actions(
                c,
                &run,
                &[
                    action("confirm_favorite", "confirm"),
                    action("remove_favorite", "remove"),
                    action("delete_file", "delete"),
                ],
            )?;
            Ok(run_json(c, "id = ?2", &run)?.unwrap()["actions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["message"].clone())
                .collect::<Vec<_>>())
        })
        .await
        .unwrap();
    assert_eq!(
        messages,
        [json!("confirm"), json!("remove"), json!("delete")]
    );
}

#[tokio::test]
async fn a_partial_run_says_which_actions_failed_and_why() {
    let (_dir, db) = open();
    let run = db
        .call(|c| {
            let run = create_run(
                c,
                "apply",
                &Policy {
                    style: "favorite_all".into(),
                    preferred: Vec::new(),
                },
                "test",
            )?;
            let add = |group: &str, id: &str| Planned {
                group: group.into(),
                kind: "add_favorite",
                provider: Some("gone".into()),
                remote_id: Some(id.into()),
                file_id: None,
                file_name: None,
                message: format!("Add Gone post {id} to favorites."),
            };
            add_actions(c, &run, &[add("a", "7"), add("b", "8")])?;
            Ok(run)
        })
        .await
        .unwrap();
    execute(&db, &run).await.unwrap();
    let run = db
        .call(move |c| Ok(run_json(c, "id = ?2", &run)?.unwrap()))
        .await
        .unwrap();
    assert_eq!(run["status"], "partial");
    assert_eq!(
        run["error"],
        "Add Gone post 7 to favorites, and 1 more like it: The action is missing its target."
    );
}

#[tokio::test]
async fn scan_rejects_invalid_options_and_cancel_is_idle_without_a_scan() {
    let (_dir, db) = open();
    assert_eq!(
        call(
            &db,
            "POST",
            "/duplicates/scan/start",
            json!({"pixelThreshold": 2})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(&db, "GET", "/duplicates/scan/status", json!({}))
            .await
            .1["status"],
        "idle"
    );
    assert_eq!(
        call(&db, "POST", "/duplicates/scan/cancel", json!({}))
            .await
            .1,
        json!({"status": "idle"})
    );
}

#[tokio::test]
async fn a_group_matched_through_a_thumbnail_is_left_unchanged() {
    let (_dir, db) = open();
    assert_eq!(
        call(&db, "GET", "/duplicates/thumbnails", json!({})).await,
        (200, json!({"enabled": false}))
    );
    assert_eq!(
        call(
            &db,
            "PUT",
            "/duplicates/thumbnails",
            json!({"enabled": "yes"})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(
            &db,
            "PUT",
            "/duplicates/thumbnails",
            json!({"enabled": true})
        )
        .await,
        (200, json!({"enabled": true}))
    );
    assert!(db.call(|c| duplicates::uses_thumbnails(c)).await.unwrap());

    let group = json!({"key": "IMAGE:640x480:here", "files": [
        {"id": "here", "path": "here.png", "width": 640, "height": 480, "sizeBytes": 10, "locationType": "LOCAL"},
        {"id": "away", "path": "away.jpg", "width": 640, "height": 480, "sizeBytes": 20, "locationType": "REMOTE"}
    ]});
    let policy = Policy {
        style: "favorite_all".into(),
        preferred: Vec::new(),
    };
    let actions = db
        .call(move |c| plan_group(c, &group, &policy, &[]))
        .await
        .unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].kind, "attention");
    assert_eq!(actions[0].file_id.as_deref(), Some("away"));
}
