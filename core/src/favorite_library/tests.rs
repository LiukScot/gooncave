use super::*;
use axum::{routing::get, Router};
use serde_json::json;
fn site(base: String) -> Site {
    Site {
        id: "fixture".into(),
        name: "Fixture".into(),
        engine: "e621".into(),
        base,
        username: Some("fake-user".into()),
        key: Some("fake-key".into()),
        cookie: None,
        enabled: true,
        public: Value::Null,
    }
}
/// Saves the fixture site as it is, as the favorites sync only runs for saved sites and
/// tags are only written for the site the post was read from.
async fn register(db: &Database, site: &Site) {
    let site = site.clone();
    db.call(move |c| {
            c.execute(
                &format!("INSERT OR IGNORE INTO user_booru_sites (id, user_id, name, engine, base_url, username, api_key, is_preset, enabled, sort_order, created_at, updated_at) VALUES ('fixture', ?1, 'Fixture', ?2, ?3, ?4, ?5, 0, 1, 0, {NOW}, {NOW})"),
                params![OWNER_ID, site.engine, site.base, site.username, site.key],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}
async fn fixture(bytes: Vec<u8>) -> (Site, tokio::task::JoinHandle<()>) {
    let app = Router::new()
            .route(
                "/file.png",
                get(move || {
                    let bytes = bytes.clone();
                    async move { bytes }
                }),
            )
            // A gelbooru post page, where the tag categories are. Post 8's page is down.
            .route(
                "/index.php",
                get(|axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                    if query.get("id").map(String::as_str) == Some("8") {
                        return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);
                    }
                    Ok(axum::response::Html("<li class='tag-type-artist'><a href='/index.php?page=wiki&amp;s=view&amp;search=test_artist'>?</a></li><li class='tag-type-general'><a href='/index.php?page=wiki&amp;s=view&amp;search=blue_eyes'>?</a></li>"))
                }),
            );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s = site(format!("http://{}", listener.local_addr().unwrap()));
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (s, task)
}
async fn import(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    post: Option<Value>,
) -> Result<(String, bool)> {
    let imported = super::import(db, t, site, id, post, || async { Ok(true) }).await?;
    let imported = imported.expect("the favorite is wanted");
    Ok((imported.file_id, imported.added))
}
fn png(dir: &Path) -> Vec<u8> {
    let file = dir.join("fixture.png");
    assert!(std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=64x64",
            "-frames:v",
            "1"
        ])
        .arg(&file)
        .status()
        .unwrap()
        .success());
    std::fs::read(file).unwrap()
}
fn post(site: &Site) -> Value {
    json!({"remoteId":"7","fileUrl":format!("{}/file.png",site.base),"tags":[{"tag":"test_artist","category":"artist"}]})
}
#[tokio::test]
async fn a_saved_favorite_remembers_its_relatives_from_the_download_and_the_next_sync() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let with = |parent: Value, children: bool| {
        let mut post = post(&site);
        post["parentId"] = parent;
        post["hasChildren"] = json!(children);
        post
    };
    let (id, _) = import(&db, &t, &site, "7", Some(with(json!("4"), false)))
        .await
        .unwrap();
    let row = |id: String| {
        db.call(move |c| {
                Ok(c.query_row(
                    "SELECT parent_id, has_children FROM file_post_relations WHERE file_id = ?1 AND source = 'fixture' AND remote_id = '7'",
                    [id],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?)),
                )?)
            })
    };
    assert_eq!(row(id.clone()).await.unwrap(), (Some("4".into()), false));
    import(&db, &t, &site, "7", Some(with(Value::Null, true)))
        .await
        .unwrap();
    assert_eq!(row(id).await.unwrap(), (None, true));
    task.abort();
}
#[tokio::test]
async fn a_favorite_downloaded_long_after_it_was_made_keeps_its_place_in_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    // Another device shared the favorite months ago; this one downloads its file only now.
    let favorited = "2026-03-30T00:00:00.000Z";
    db.call(move |c| {
        c.execute(
            &format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'fixture','7','elsewhere.png',?2,{NOW})"),
            params![OWNER_ID, favorited],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let (id, _) = import(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        "7",
        Some(post(&site)),
    )
    .await
    .unwrap();
    let date = db
        .call(move |c| {
            Ok(
                c.query_row("SELECT gallery_at FROM files WHERE id = ?1", [id], |r| {
                    r.get::<_, String>(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(date, favorited);
    task.abort();
}
#[tokio::test]
async fn a_post_downloaded_while_its_site_is_removed_stays_as_a_plain_file() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(png(dir.path())).await;
    // No `register`: the site is already gone when the download finishes.
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let t = Transport {
        allow_loopback: true,
    };
    import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    let left = db
            .call(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT count(*) FROM files) || ',' || (SELECT count(*) FROM favorite_items)
                       || ',' || (SELECT count(*) FROM file_tags WHERE source = 'fixture')",
                    [],
                    |r| r.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap();
    assert_eq!(left, "1,0,0");
    task.abort();
}
#[tokio::test]
async fn a_favorite_left_in_the_sync_folder_is_not_downloaded_again() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let (id, _) = import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    let path = saved(&db, &site, "7").await.unwrap().unwrap().1;
    // What freeing space does on a device that keeps only some originals.
    std::fs::remove_file(&path).unwrap();
    db.call(|c| {
        c.execute("UPDATE files SET location_type = 'REMOTE'", [])?;
        Ok(())
    })
    .await
    .unwrap();
    let (again, added) = import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    assert_eq!((again, added), (id, false));
    assert!(
        !Path::new(&path).exists(),
        "the favorite stays in the sync folder"
    );
    task.abort();
}
#[tokio::test]
async fn a_favorite_saved_under_another_devices_site_key_is_not_downloaded_again() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let (id, _) = import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    db.call(|c| {
        c.execute(
            "UPDATE favorite_items SET provider = 'other-device-site'",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let (again, added) = import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    assert_eq!((again, added), (id, false));
    let keys = db
            .call(|c| Ok(c.query_row("SELECT group_concat(provider, ' ') FROM (SELECT provider FROM favorite_items ORDER BY provider)", [], |r| r.get::<_, String>(0))?))
            .await
            .unwrap();
    assert_eq!(keys, "fixture other-device-site");
    let dates = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT count(DISTINCT created_at) FROM favorite_items",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(dates, 1, "the adopted favorite keeps its date");
    assert!(remove_local(&db, &site, "7").await.unwrap());
    let left = db
        .call(|c| {
            Ok(c.query_row("SELECT count(*) FROM favorite_items", [], |r| {
                r.get::<_, i64>(0)
            })?)
        })
        .await
        .unwrap();
    assert_eq!(
        left, 0,
        "unfavoriting removes the post under every site key"
    );
    task.abort();
}
#[tokio::test]
async fn a_favorite_from_a_site_without_tag_categories_reads_them_from_its_page() {
    // Rule34's API sends every tag as general: only the post's page says which is the artist.
    let dir = tempfile::tempdir().unwrap();
    let (mut site, task) = fixture(png(dir.path())).await;
    site.engine = "gelbooru".into();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let general = |id: &str| {
        let mut post = post(&site);
        post["remoteId"] = json!(id);
        post["tags"] = json!([{"tag":"test_artist","category":"general"},{"tag":"blue_eyes","category":"general"}]);
        post
    };
    let tags = |id: String| {
        db.call(move |c| {
            let mut statement = c.prepare(
                "SELECT tag || ':' || category FROM file_tags WHERE file_id = ?1 ORDER BY tag",
            )?;
            let rows = statement
                .query_map([id], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.join(","))
        })
    };
    let (id, _) = import(&db, &t, &site, "7", Some(general("7")))
        .await
        .unwrap();
    assert_eq!(
        tags(id).await.unwrap(),
        "blue_eyes:general,test_artist:artist"
    );
    let waiting = || db.site_tags.waiting.lock().unwrap().contains("fixture");
    assert!(!waiting());
    // Without its page the favorite is still saved, with the tags the API gave.
    let (id, added) = import(&db, &t, &site, "8", Some(general("8")))
        .await
        .unwrap();
    assert!(added);
    assert_eq!(
        tags(id).await.unwrap(),
        "blue_eyes:general,test_artist:general"
    );
    // The tag refresh after the next favorites sync reads its page again.
    assert!(waiting());
    task.abort();
}
#[tokio::test]
async fn favorite_import_is_idempotent_persists_tags_and_removes_only_its_managed_copy() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes).await;
    let data = dir.path().join("data");
    let root = dir.path().join("library");
    let db = Database::open(&data, &root).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let (id, added) = import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    assert!(added);
    let (again, added) = import(&db, &t, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    assert_eq!(id, again);
    assert!(!added);
    let path = saved(&db, &site, "7").await.unwrap().unwrap().1;
    assert!(Path::new(&path).is_file());
    db.call(move|c| {assert_eq!(c.query_row("SELECT count(*) FROM file_tags WHERE file_id=?1 AND canonical_tag='test_artist' AND category='artist'",[id],|r|r.get::<_,i64>(0))?,1);Ok(())}).await.unwrap();
    drop(db);
    let db = Database::open(&data, &root).unwrap();
    register(&db, &site).await;
    assert!(saved(&db, &site, "7").await.unwrap().is_some());
    std::fs::write(root.join("unrelated.txt"), b"keep").unwrap();
    let lookup = path.clone();
    let sha = db
        .call(move |c| {
            Ok(
                c.query_row("SELECT sha256 FROM files WHERE path = ?1", [lookup], |r| {
                    r.get::<_, String>(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert!(remove_local(&db, &site, "7").await.unwrap());
    assert!(!Path::new(&path).exists());
    assert!(root.join("unrelated.txt").exists());
    assert!(saved(&db, &site, "7").await.unwrap().is_none());
    // Gone for good: nothing to restore, and its synced record cannot bring it back as a
    // file with no original.
    let ghost = db
        .call(move |c| {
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
    task.abort();
}
#[tokio::test]
async fn a_file_saved_before_the_site_info_existed_gets_it_from_the_next_sync() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(png(dir.path())).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let stored = |db: Database| async move {
        db.call(|c| {
            Ok(c.query_row(
                "SELECT site_info FROM favorite_items WHERE remote_id='7'",
                [],
                |r| r.get::<_, Option<String>>(0),
            )?)
        })
        .await
        .unwrap()
    };
    let mut full = post(&site);
    full["score"] = json!(22);
    full["rating"] = json!("e");
    import(&db, &t, &site, "7", Some(full.clone()))
        .await
        .unwrap();
    let info: Value = serde_json::from_str(&stored(db.clone()).await.unwrap()).unwrap();
    assert_eq!(
        (info["score"].clone(), info["rating"].clone()),
        (json!(22), json!("e"))
    );
    assert_eq!(info["engine"], "e621");
    // A file imported before the column existed has none; the next sync page fills it.
    db.call(|c| Ok(c.execute("UPDATE favorite_items SET site_info=NULL", [])?))
        .await
        .unwrap();
    let (_, added) = import(&db, &t, &site, "7", Some(full)).await.unwrap();
    assert!(!added);
    assert!(stored(db.clone()).await.is_some());
    // A post with none of the facts leaves what is stored alone.
    let mut bare = post(&site);
    bare["score"] = Value::Null;
    bare["rating"] = Value::Null;
    bare["createdAt"] = Value::Null;
    bare["uploader"] = Value::Null;
    bare["favCount"] = Value::Null;
    import(&db, &t, &site, "7", Some(bare)).await.unwrap();
    assert!(stored(db).await.is_some());
    task.abort();
}
#[tokio::test]
async fn a_favorite_with_known_content_takes_the_place_of_the_file_that_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(png(dir.path())).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let transport = Transport {
        allow_loopback: true,
    };
    import(&db, &transport, &site, "7", Some(post(&site)))
        .await
        .unwrap();
    let old = "2020-01-02T03:04:05.678Z";
    db.call(move |c| {
        c.execute("UPDATE files SET gallery_at = ?1", [old])?;
        Ok(())
    })
    .await
    .unwrap();

    import(&db, &transport, &site, "8", Some(post(&site)))
        .await
        .unwrap();
    let places: Vec<String> = db
        .call(|c| {
            let mut s = c.prepare("SELECT gallery_at FROM files ORDER BY path")?;
            let rows = s
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(places, [old, old], "the second copy is not new");
    task.abort();
}
#[tokio::test]
async fn failed_media_download_never_leaves_a_file_or_favorite_record() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(b"<html>Login required</html>".to_vec()).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    assert!(import(
        &db,
        &Transport {
            allow_loopback: true
        },
        &site,
        "7",
        Some(post(&site))
    )
    .await
    .is_err());
    assert_eq!(std::fs::read_dir(&db.library().root).unwrap().count(), 0);
    assert!(saved(&db, &site, "7").await.unwrap().is_none());
    task.abort();
}
#[tokio::test]
async fn moved_and_shared_files_survive_unfavorite() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(png(dir.path())).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let (id, _) = import(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        "7",
        Some(post(&site)),
    )
    .await
    .unwrap();
    let path = saved(&db, &site, "7").await.unwrap().unwrap().1;
    let shared = path.clone();
    db.call(move|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'other','8',?2,{NOW},{NOW})"),params![OWNER_ID,shared])?;Ok(())}).await.unwrap();
    assert!(!remove_local(&db, &site, "7").await.unwrap());
    assert!(Path::new(&path).exists());
    let moved = db.library().root.join("keep.png");
    std::fs::rename(&path, &moved).unwrap();
    let moved_text = moved.to_string_lossy().to_string();
    db.call(move |c| {
        c.execute(
            "UPDATE files SET path=?1 WHERE id=?2",
            params![moved_text, id],
        )?;
        c.execute(
            "UPDATE favorite_items SET file_path=?1 WHERE provider='other'",
            params![moved_text],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut other = site.clone();
    other.id = "other".into();
    assert!(!remove_local(&db, &other, "8").await.unwrap());
    assert!(moved.exists());
    task.abort();
}
#[tokio::test]
async fn the_last_favorite_of_another_site_deletes_the_downloaded_file() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(png(dir.path())).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    import(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        "7",
        Some(post(&site)),
    )
    .await
    .unwrap();
    let path = saved(&db, &site, "7").await.unwrap().unwrap().1;
    let shared = path.clone();
    db.call(move|c|{c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,created_at,updated_at) VALUES (?1,'other','8',?2,{NOW},{NOW})"),params![OWNER_ID,shared])?;Ok(())}).await.unwrap();
    let mut other = site.clone();
    other.id = "other".into();
    // The file is named after the first site; the other site's favorite goes last.
    assert!(!remove_local(&db, &site, "7").await.unwrap());
    assert!(Path::new(&path).exists());
    assert!(remove_local(&db, &other, "8").await.unwrap());
    assert!(!Path::new(&path).exists());
    task.abort();
}
#[cfg(unix)]
#[tokio::test]
async fn replaced_download_symlink_cannot_delete_an_outside_file() {
    let dir = tempfile::tempdir().unwrap();
    let (site, task) = fixture(png(dir.path())).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    import(
        &db,
        &Transport {
            allow_loopback: true,
        },
        &site,
        "7",
        Some(post(&site)),
    )
    .await
    .unwrap();
    let path = saved(&db, &site, "7").await.unwrap().unwrap().1;
    let outside = dir.path().join("keep.txt");
    std::fs::write(&outside, b"keep").unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    assert!(remove_local(&db, &site, "7").await.is_err());
    assert_eq!(std::fs::read(outside).unwrap(), b"keep");
    task.abort();
}

/// The iPhone downloads a favorite's file in the background; the core adds that file instead of
/// downloading it again, and refuses one that is not the media it claims to be.
#[tokio::test]
async fn a_file_the_system_downloaded_becomes_the_favorite_without_a_second_download() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    // An address nothing answers: a second download would fail the test.
    let app = Router::new().route(
        "/posts/{id}",
        get(
            |axum::extract::Path(id): axum::extract::Path<String>| async move {
                let id = id.trim_end_matches(".json").parse::<u64>().unwrap();
                axum::Json(json!({"post": {"id": id,
                    "file": {"url": format!("https://cdn.invalid/{id}.png"), "ext": "png"},
                    "tags": {"general": ["blue"]}, "pools": [], "relationships": {}}}))
            },
        ),
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let site = site(base);
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };

    let part = db.library().root.join(".favorite-part.png");
    std::fs::write(&part, png(dir.path())).unwrap();
    adopt(&db, &t, &site, "7", &part).await.unwrap();
    let path = saved(&db, &site, "7").await.unwrap().unwrap().1;
    assert!(Path::new(&path).is_file());
    assert!(!part.exists(), "the downloaded file moved into the library");

    let damaged = db.library().root.join(".favorite-damaged.png");
    std::fs::write(&damaged, b"not a picture").unwrap();
    let error = adopt(&db, &t, &site, "8", &damaged).await.unwrap_err();
    assert!(error.to_string().starts_with(MISMATCH), "{error}");
    assert!(saved(&db, &site, "8").await.unwrap().is_none());
    task.abort();
}
#[tokio::test]
async fn a_downloaded_favorite_counts_as_compared_with_its_own_post() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes.clone()).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let mut sized = post(&site);
    sized["width"] = json!(64);
    sized["height"] = json!(64);
    sized["fileExt"] = json!("png");
    sized["fileSize"] = json!(bytes.len());
    import(&db, &t, &site, "7", Some(sized)).await.unwrap();
    let mut unsized_post = post(&site);
    unsized_post["remoteId"] = json!("9");
    unsized_post["fileUrl"] = json!(format!("{}/file.png?other", site.base));
    import(&db, &t, &site, "9", Some(unsized_post))
        .await
        .unwrap();

    let checks: Vec<(String, String, bool)> = db
        .call(|c| {
            let mut s = c.prepare(
                "SELECT remote_id, outcome, announced IS NOT NULL FROM quality_checks ORDER BY remote_id",
            )?;
            let rows = s
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(
        checks,
        [
            ("7".to_owned(), "not-better".to_owned(), true),
            ("9".to_owned(), "no-size".to_owned(), false)
        ]
    );
    task.abort();
}

#[tokio::test]
async fn a_download_is_bounded_by_the_size_the_site_gives_not_by_a_fixed_limit() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = png(dir.path());
    let (site, task) = fixture(bytes.clone()).await;
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    register(&db, &site).await;
    let t = Transport {
        allow_loopback: true,
    };
    let sized = |size: usize| {
        let mut p = post(&site);
        p["fileSize"] = json!(size);
        p
    };
    let error = import(&db, &t, &site, "7", Some(sized(bytes.len() / 2)))
        .await
        .unwrap_err();
    assert!(error.to_string().starts_with(TOO_LARGE), "{error}");
    assert!(saved(&db, &site, "7").await.unwrap().is_none());
    // A site that rounds its size down a little still gets its file saved.
    import(&db, &t, &site, "7", Some(sized(bytes.len() * 95 / 100)))
        .await
        .unwrap();
    assert!(saved(&db, &site, "7").await.unwrap().is_some());
    task.abort();
}

#[test]
fn the_limit_leaves_room_for_rounding_and_none_without_a_size() {
    assert_eq!(download_limit(Some(1000)), Some(1100));
    assert_eq!(download_limit(None), None);
}

#[test]
fn the_free_space_of_the_library_disk_is_read() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    assert!(free_space(dir.path()).is_some_and(|free| free > 0));
    assert_eq!(free_space(&dir.path().join("missing")), None);
}
