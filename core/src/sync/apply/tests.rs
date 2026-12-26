use super::apply;
use crate::{
    db::Database,
    sync::{tests::fixtures, Device},
    Error,
};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

struct Here {
    _dir: tempfile::TempDir,
    db: Database,
}

async fn device(with_picture: bool) -> Here {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    if with_picture {
        let files = fixtures();
        std::fs::copy(&files.first, db.library().root.join("a.png")).unwrap();
        crate::library::scan(&db).await.unwrap();
    }
    Here { _dir: dir, db }
}

impl Here {
    async fn apply(&self, kind: &str, key: &[&str], data: Option<Value>) -> crate::Result<bool> {
        let kind = kind.to_owned();
        let key: Vec<String> = key.iter().map(|part| (*part).to_owned()).collect();
        self.db
            .call(move |c| {
                let device = Device::load(c)?;
                apply(c, &device, &kind, &key, data.as_ref(), &mut Vec::new())
            })
            .await
    }

    async fn value(&self, query: &str) -> Option<String> {
        let query = query.to_owned();
        self.db
            .call(move |c| {
                Ok(c.query_row(&query, [], |r| r.get::<_, Option<String>>(0))
                    .optional()?
                    .flatten())
            })
            .await
            .unwrap()
    }

    async fn pools(&self) -> Vec<String> {
        self.db
            .call(|c| {
                let pools = crate::subscription_store::pools(c)?;
                Ok(pools.into_iter().map(|pool| pool.pool_id).collect())
            })
            .await
            .unwrap()
    }

    async fn sha(&self) -> String {
        self.value("SELECT sha256 FROM files").await.unwrap()
    }
}

fn remote(result: crate::Result<bool>) -> String {
    match result {
        Err(Error::Remote(message)) => message,
        other => panic!("expected a remote error, got {other:?}"),
    }
}

#[tokio::test]
async fn a_kind_from_a_newer_version_waits_and_a_short_key_is_refused() {
    let here = device(false).await;
    assert!(!here.apply("comment", &["x"], None).await.unwrap());
    let refused = here
        .apply("alias", &[], Some(json!({"consequent": "cat"})))
        .await;
    assert_eq!(remote(refused), "A alias sync record has an invalid key.");
}

#[tokio::test]
async fn custom_aliases_are_added_changed_and_removed() {
    let here = device(false).await;
    let consequent =
        "SELECT consequent FROM tag_aliases WHERE antecedent = 'kitty' AND source = 'custom'";
    assert!(here
        .apply("alias", &["kitty"], Some(json!({"consequent": "cat"})))
        .await
        .unwrap());
    assert!(here
        .apply("alias", &["kitty"], Some(json!({"consequent": "feline"})))
        .await
        .unwrap());
    assert_eq!(here.value(consequent).await.as_deref(), Some("feline"));
    assert!(here.apply("alias", &["kitty"], None).await.unwrap());
    assert_eq!(here.value(consequent).await, None);
}

#[tokio::test]
async fn only_shared_settings_are_written_and_removed() {
    let here = device(false).await;
    let read = |name: &str| format!("SELECT value FROM user_settings WHERE key = '{name}'");
    assert!(!here
        .apply("setting", &["sync.connection"], Some(json!({"value": 1})))
        .await
        .unwrap());
    assert_eq!(here.value(&read("sync.connection")).await, None);
    assert!(here
        .apply("setting", &["trash.enabled"], Some(json!({"value": false})))
        .await
        .unwrap());
    assert_eq!(
        here.value(&read("trash.enabled")).await.as_deref(),
        Some("false")
    );
    assert!(here
        .apply("setting", &["trash.enabled"], None)
        .await
        .unwrap());
    assert_eq!(here.value(&read("trash.enabled")).await, None);
    let missing = here
        .apply("setting", &["trash.enabled"], Some(json!({})))
        .await;
    assert_eq!(remote(missing), "A sync record lacks value.");
}

#[tokio::test]
async fn tagger_results_arrive_but_are_never_removed() {
    let here = device(false).await;
    let results = "SELECT results FROM wd14_results WHERE sha256 = 'abc' AND model = 'm'";
    assert!(here
        .apply("wd14", &["abc", "m"], Some(json!({"results": "[1]"})))
        .await
        .unwrap());
    assert!(here.apply("wd14", &["abc", "m"], None).await.unwrap());
    assert_eq!(here.value(results).await.as_deref(), Some("[1]"));
}

#[tokio::test]
async fn trash_refuses_a_malformed_time_that_would_purge_the_file_at_once() {
    let here = device(false).await;
    let at = "SELECT trashed_at FROM trash WHERE sha256 = 'abc'";
    let refused = here
        .apply("trash", &["abc"], Some(json!({"trashedAt": "yesterday"})))
        .await;
    assert_eq!(
        remote(refused),
        "The trash sync record has an invalid time: yesterday"
    );
    assert_eq!(here.value(at).await, None);
    let time = "2026-01-01T00:00:00.000Z";
    assert!(here
        .apply("trash", &["abc"], Some(json!({"trashedAt": time})))
        .await
        .unwrap());
    assert_eq!(here.value(at).await.as_deref(), Some(time));
    assert!(here.apply("trash", &["abc"], None).await.unwrap());
    assert_eq!(here.value(at).await, None);
}

#[tokio::test]
async fn a_source_is_stored_once_per_search_and_waits_for_its_file() {
    let here = device(true).await;
    let sha = here.sha().await;
    let run = json!({"cachedHit": false, "score": 91.5, "sourceUrl": "https://example.org/post/1",
            "thumbUrl": null, "results": null, "createdAt": "2026-01-01T00:00:00.000Z",
            "completedAt": "2026-01-01T00:00:01.000Z"});
    let count = "SELECT CAST(count(*) AS TEXT) FROM provider_runs WHERE provider = 'SAUCENAO' AND status = 'COMPLETED'";
    assert!(!here
        .apply("source", &["missing", "SAUCENAO"], Some(run.clone()))
        .await
        .unwrap());
    for _ in 0..2 {
        assert!(here
            .apply("source", &[&sha, "SAUCENAO"], Some(run.clone()))
            .await
            .unwrap());
    }
    assert_eq!(here.value(count).await.as_deref(), Some("1"));
    here.db.call(|c| {
        c.execute("INSERT INTO provider_runs(id,file_id,provider,status,cached_hit,created_at)
            SELECT 'local',file_id,provider,status,0,created_at FROM provider_runs WHERE provider='SAUCENAO'", [])?;
        Ok(())
    }).await.unwrap();
    assert!(here
        .apply("source", &[&sha, "SAUCENAO"], None)
        .await
        .unwrap());
    assert_eq!(here.value(count).await.as_deref(), Some("0"));
    assert_eq!(
        here.value("SELECT id FROM provider_runs WHERE imported=0 AND provider='SAUCENAO'")
            .await
            .as_deref(),
        Some("local")
    );
}

#[tokio::test]
async fn invalid_automatic_search_consent_is_rejected() {
    let here = device(false).await;
    let result = here
        .apply(
            "setting",
            &["source_automatic"],
            Some(json!({"value":"yes"})),
        )
        .await;
    assert_eq!(remote(result), "A sync record has an invalid value.");
}

#[tokio::test]
async fn a_suppressed_tag_follows_every_copy_of_the_file() {
    let here = device(true).await;
    let sha = here.sha().await;
    let created = "SELECT created_at FROM file_tag_suppressions WHERE tag = 'blurry'";
    let time = "2026-01-01T00:00:00.000Z";
    assert!(here
        .apply(
            "suppression",
            &[&sha, "blurry"],
            Some(json!({"createdAt": time}))
        )
        .await
        .unwrap());
    assert_eq!(here.value(created).await.as_deref(), Some(time));
    assert!(here
        .apply("suppression", &[&sha, "blurry"], None)
        .await
        .unwrap());
    assert_eq!(here.value(created).await, None);
    // A record of a file this device lacks waits; its deletion has nothing to wait for.
    let waiting = here.apply(
        "suppression",
        &["missing", "blurry"],
        Some(json!({"createdAt": time})),
    );
    assert!(!waiting.await.unwrap());
    assert!(here
        .apply("suppression", &["missing", "blurry"], None)
        .await
        .unwrap());
}

fn site(base: &str) -> Value {
    json!({"name": "Example", "engine": "danbooru", "baseUrl": base, "isPreset": false,
            "presetKey": null, "enabled": true, "sortOrder": 1})
}

#[tokio::test]
async fn a_site_and_the_pools_followed_on_it_arrive_and_leave() {
    let here = device(false).await;
    let shared = "url:https://example.org";
    let pool = json!({"siteName": "Example", "name": "Pool", "postCount": 3, "coverUrl": null});
    assert!(!here
        .apply("pool", &[shared, "12"], Some(pool.clone()))
        .await
        .unwrap());

    assert!(here
        .apply("site", &[shared], Some(site("https://example.org")))
        .await
        .unwrap());
    let id = here
        .value("SELECT id FROM user_booru_sites WHERE base_url = 'https://example.org'")
        .await
        .unwrap();
    let mut renamed = site("https://example.org");
    renamed["name"] = json!("Renamed");
    assert!(here.apply("site", &[shared], Some(renamed)).await.unwrap());
    assert_eq!(
        here.value(&format!(
            "SELECT name FROM user_booru_sites WHERE id = '{id}'"
        ))
        .await
        .as_deref(),
        Some("Renamed")
    );

    assert!(here
        .apply("pool", &[shared, "12"], Some(pool.clone()))
        .await
        .unwrap());
    assert_eq!(here.pools().await, ["12"]);
    let mut unknown = pool.clone();
    unknown["extra"] = json!(1);
    let refused = here.apply("pool", &[shared, "13"], Some(unknown)).await;
    assert_eq!(remote(refused), "A pool sync record is invalid.");
    assert!(here.apply("pool", &[shared, "12"], None).await.unwrap());
    assert!(here.pools().await.is_empty());
    assert!(here.apply("pool", &[shared, "12"], None).await.unwrap());

    assert!(here.apply("site", &[shared], None).await.unwrap());
    assert_eq!(
        here.value(&format!(
            "SELECT id FROM user_booru_sites WHERE id = '{id}'"
        ))
        .await,
        None
    );
    assert!(here.apply("site", &[shared], None).await.unwrap());
}

#[tokio::test]
async fn a_site_with_an_overlong_preset_key_is_refused() {
    let here = device(false).await;
    let mut long = site("https://example.org");
    long["presetKey"] = json!("k".repeat(101));
    let refused = here
        .apply("site", &["url:https://example.org"], Some(long))
        .await;
    assert_eq!(
        remote(refused),
        "A site sync record has an invalid presetKey."
    );
}

#[tokio::test]
async fn a_favorite_choice_needs_its_site_and_a_valid_time() {
    let here = device(false).await;
    let shared = "url:https://example.org";
    let choice = json!({"choice": "keep", "changedAt": "not a time"});
    assert!(!here
        .apply("favorite_choice", &[shared, "1"], Some(choice.clone()))
        .await
        .unwrap());
    here.apply("site", &[shared], Some(site("https://example.org")))
        .await
        .unwrap();
    let refused = here
        .apply("favorite_choice", &[shared, "1"], Some(choice))
        .await;
    assert_eq!(
        remote(refused),
        "A favorite_choice sync record has an invalid changedAt."
    );
    assert!(here
        .apply("favorite_choice", &[shared, "1"], None)
        .await
        .unwrap());
}

#[tokio::test]
async fn applied_records_export_back_with_the_same_data() {
    let here = device(true).await;
    let sha = here.sha().await;
    let shared = "url:https://example.org";
    let time = "2026-01-01T00:00:00.000Z";
    let records: Vec<(&str, Vec<&str>, Value)> = vec![
        ("site", vec![shared], site("https://example.org")),
        ("setting", vec!["source_targets"], json!({"value":[shared]})),
        ("setting", vec!["source_display"], json!({"value":[shared]})),
        ("setting", vec!["source_automatic"], json!({"value":false})),
        ("alias", vec!["kitty"], json!({"consequent": "cat"})),
        ("wd14", vec![&sha, "m"], json!({"results": "[1]"})),
        ("trash", vec![&sha], json!({"trashedAt": time})),
        (
            "suppression",
            vec![&sha, "blurry"],
            json!({"createdAt": time}),
        ),
        ("vote", vec![&sha], json!({"score": 3, "lastVoteAt": time})),
        (
            "source",
            vec![&sha, "SAUCENAO"],
            json!({"cachedHit": false, "score": 91.5,
                "sourceUrl": "https://example.org/post/1", "thumbUrl": null, "results": null,
                "createdAt": time, "completedAt": time}),
        ),
        (
            "relation",
            vec![&sha, shared],
            json!({"remoteId": "7", "parentId": null,
                "hasChildren": false, "poolIds": null}),
        ),
        (
            "tag",
            vec![&sha, "cat", shared],
            json!({"category": "general", "score": null,
                "sourceUrl": null, "canonical": "cat"}),
        ),
        ("read_file", vec![&sha], json!({"readAt": time})),
        ("opened_file", vec![&sha], json!({"readAt": time})),
        ("read_post", vec![shared, "9"], json!({"readAt": time})),
        (
            "pool",
            vec![shared, "12"],
            json!({"siteName": "Example", "name": "Pool",
                "postCount": 3, "coverUrl": null}),
        ),
    ];
    for (kind, key, data) in &records {
        assert!(
            here.apply(kind, key, Some(data.clone())).await.unwrap(),
            "{kind}"
        );
    }
    let local_site = here
        .value("SELECT id FROM user_booru_sites WHERE base_url='https://example.org'")
        .await
        .unwrap();
    for name in ["source_targets", "source_display"] {
        let saved = here
            .value(&format!(
                "SELECT json_extract(value,'$[0]') FROM user_settings WHERE key='{name}'"
            ))
            .await;
        assert_eq!(saved.as_ref(), Some(&local_site));
    }
    assert_eq!(
        here.value("SELECT CAST(imported AS TEXT) FROM provider_runs WHERE provider='SAUCENAO'")
            .await
            .as_deref(),
        Some("1")
    );
    let exported = here
        .db
        .call(|c| super::super::export(c, &Device::load(c)?))
        .await
        .unwrap();
    for (kind, key, data) in records {
        let text = exported
            .get(&(kind.to_owned(), super::super::key(&key)))
            .unwrap_or_else(|| panic!("{kind} {key:?} is not exported"));
        let mut found: Value = serde_json::from_str(text).unwrap();
        // The device fills in what the site row holds beyond the record.
        if kind == "site" {
            found
                .as_object_mut()
                .unwrap()
                .retain(|name, _| data.get(name).is_some());
        }
        assert_eq!(found, data, "{kind}");
    }
}

#[tokio::test]
async fn invalid_activity_seed_is_rejected() {
    let here = device(false).await;
    let result = here
        .apply("setting", &["activity.group"], Some(json!({"value":"bad"})))
        .await;
    assert_eq!(remote(result), "A sync record has an invalid value.");
}
