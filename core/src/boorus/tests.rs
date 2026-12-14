use super::*;

#[tokio::test]
async fn keys_of_other_devices_are_adopted_after_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute_batch(&format!("
                INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                  VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                  VALUES ('f', 'd', '/library/a.png', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, source_url, created_at, updated_at) VALUES
                  ('f', 'wolf', 'wolf', 'species', '62b70f81-8605-4841-b7ce-2215cd0dc6e7', 'https://www.furaffinity.net/view/1/', {NOW}, {NOW});
            "))?;
            Ok(())
        })
        .await
        .unwrap();
    adopt_foreign_site_keys_in_background(&db).await.unwrap();
    let source: String = db
        .call(|c| Ok(c.query_row("SELECT source FROM file_tags", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(source, "FURAFFINITY");
}

#[tokio::test]
async fn a_failed_adoption_leaves_every_row_for_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute_batch(&format!("
                INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                  VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                  VALUES ('f', 'd', '/library/a.png', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, source_url, created_at, updated_at) VALUES
                  ('f', 'wolf', 'wolf', 'species', '62b70f81-8605-4841-b7ce-2215cd0dc6e7', 'https://www.furaffinity.net/view/1/', {NOW}, {NOW});
                INSERT INTO file_post_relations (file_id, source, remote_id, has_children, updated_at)
                  VALUES ('f', '62b70f81-8605-4841-b7ce-2215cd0dc6e7', '1', 0, {NOW});
                CREATE TEMP TRIGGER stop BEFORE UPDATE ON file_post_relations BEGIN SELECT RAISE(ABORT, 'stopped'); END;
            "))?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(adopt_foreign_site_keys_in_background(&db).await.is_err());
    db.call(|c| Ok(c.execute_batch("DROP TRIGGER stop")?))
        .await
        .unwrap();
    // The address that names the site is in the tags, so they must not move without the relation.
    adopt_foreign_site_keys_in_background(&db).await.unwrap();
    let relation: String = db
        .call(|c| Ok(c.query_row("SELECT source FROM file_post_relations", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(relation, "FURAFFINITY");
}

#[tokio::test]
async fn keys_of_sites_from_other_devices_move_to_the_site_at_the_same_address() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
            c.execute_batch(&format!("
                INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
                  VALUES ('local-rule34', '{OWNER_ID}', 'Rule34', 'gelbooru', 'https://api.rule34.xxx', 0, 1, 0, {NOW}, {NOW});
                INSERT INTO folders (id, user_id, path, type, status, created_at, updated_at)
                  VALUES ('d', '{OWNER_ID}', '/library', 'LOCAL', 'ACTIVE', {NOW}, {NOW});
                INSERT INTO files (id, folder_id, path, size_bytes, mtime, sha256, media_type, location_type, created_at, updated_at)
                  VALUES ('f', 'd', '/library/a.png', 1, {NOW}, 'sha', 'IMAGE', 'LOCAL', {NOW}, {NOW});
                INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, source_url, created_at, updated_at) VALUES
                  ('f', 'wolf', 'wolf', 'species', '62b70f81-8605-4841-b7ce-2215cd0dc6e7', 'https://www.furaffinity.net/view/1/', {NOW}, {NOW}),
                  ('f', 'fur', 'fur', 'general', '62b70f81-8605-4841-b7ce-2215cd0dc6e7', 'https://www.furaffinity.net/view/1/', {NOW}, {NOW}),
                  ('f', 'fur', 'fur', 'general', 'FURAFFINITY', 'https://www.furaffinity.net/view/1/', {NOW}, {NOW}),
                  ('f', 'tail', 'tail', 'general', '8e98151b-689b-45b4-a5ba-4296996a758c', 'https://rule34.xxx/index.php?page=post&s=view&id=2', {NOW}, {NOW}),
                  ('f', 'ear', 'ear', 'general', '0b3e5c55-0000-4000-8000-000000000000', 'https://unknown.example/post/3', {NOW}, {NOW}),
                  ('f', 'paw', 'paw', 'general', 'MANUAL', NULL, {NOW}, {NOW});
                INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, created_at, updated_at) VALUES
                  ('{OWNER_ID}', '8abebaf8-9199-4f5d-85eb-d45e55b9dab5', '1', '/library/a.png', 'https://www.furaffinity.net/view/1/', '2024-01-01T00:00:00.000Z', {NOW}),
                  ('{OWNER_ID}', 'FURAFFINITY', '1', '/library/again.png', 'https://www.furaffinity.net/view/1/', '2026-10-16T19:46:00.000Z', {NOW}),
                  ('{OWNER_ID}', '62b70f81-8605-4841-b7ce-2215cd0dc6e7', '2', '/library/a.png', 'https://www.furaffinity.net/view/2/', '2024-01-02T00:00:00.000Z', {NOW});
                INSERT INTO file_post_relations (file_id, source, remote_id, has_children, updated_at)
                  VALUES ('f', '8e98151b-689b-45b4-a5ba-4296996a758c', '2', 0, {NOW});
            "))?;
            adopt_foreign_site_keys(c)?;
            Ok(())
        })
        .await
        .unwrap();
    let (tags, favorites, relations) = db
            .call(|c| {
                Ok((
                    c.query_row("SELECT group_concat(tag || ':' || source, ' ') FROM (SELECT * FROM file_tags ORDER BY tag)", [], |r| r.get::<_, String>(0))?,
                    c.query_row("SELECT group_concat(provider || ':' || remote_id || ':' || file_path || ':' || created_at, ' ') FROM (SELECT * FROM favorite_items ORDER BY remote_id)", [], |r| r.get::<_, String>(0))?,
                    c.query_row("SELECT group_concat(source) FROM file_post_relations", [], |r| r.get::<_, String>(0))?,
                ))
            })
            .await
            .unwrap();
    assert_eq!(tags, "ear:0b3e5c55-0000-4000-8000-000000000000 fur:FURAFFINITY paw:MANUAL tail:local-rule34 wolf:FURAFFINITY");
    assert_eq!(
            favorites,
            "FURAFFINITY:1:/library/a.png:2024-01-01T00:00:00.000Z FURAFFINITY:2:/library/a.png:2024-01-02T00:00:00.000Z",
            "a favorite keeps its original save, not the copy downloaded again"
        );
    assert_eq!(relations, "local-rule34");
}

#[tokio::test]
async fn sites_are_listed_by_name_whatever_the_case() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    db.call(|c| {
        for (id, name, order) in [("a", "rule34", 0), ("b", "Danbooru", 1), ("c", "e926", 2)] {
            c.execute(
                &format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, enabled, sort_order, created_at, updated_at)
                  VALUES (?1, '{OWNER_ID}', ?2, 'danbooru', 'https://' || ?1 || '.example', 0, 1, ?3, {NOW}, {NOW})"),
                params![id, name, order],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let names: Vec<String> = sites(&db)
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["Danbooru", "e926", "rule34"]);
}

#[tokio::test]
async fn a_new_site_syncs_and_favorites_matches_unless_asked_not_to() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
    let add = |name: &str, extra: Value| {
        let mut body = json!({"name": name, "engine": "danbooru", "baseUrl": format!("https://{name}.example")});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        create(State(db.clone()), Ok(Json(body)))
    };
    add("plain", json!({})).await.unwrap();
    add(
        "off",
        json!({"siteAutoSyncMidnight": false, "siteAutoFavEnabled": false}),
    )
    .await
    .unwrap();
    let sites = sites(&db).await.unwrap();
    let flags = |name: &str| {
        let site = &sites.iter().find(|s| s.name == name).unwrap().public;
        (
            site["siteAutoSyncMidnight"].clone(),
            site["siteAutoFavEnabled"].clone(),
        )
    };
    assert_eq!(flags("plain"), (json!(true), json!(true)));
    assert_eq!(flags("off"), (json!(false), json!(false)));
}
