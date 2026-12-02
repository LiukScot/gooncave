//! Writes remote records into the shared tables, one function per kind.

use super::{chosen_at, preferred_sites, Device, SHARED_SETTINGS};
use crate::{
    db::{write_setting, OWNER_ID},
    library::NOW,
    Error, Result,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Writes one remote record into the shared tables. Returns `false` when this device lacks the
/// file or site it belongs to; it is tried again on later cycles.
pub(super) fn apply(
    tx: &Connection,
    device: &Device,
    kind: &str,
    key: &[String],
    data: Option<&Value>,
    freed: &mut Vec<String>,
) -> Result<bool> {
    let r = Record {
        tx,
        device,
        kind,
        key,
        data,
    };
    match kind {
        "site" => site(&r, freed),
        "setting" => setting(&r),
        "alias" => alias(&r),
        "wd14" => wd14(&r),
        "trash" => trash(&r),
        "file" => file(&r),
        "tag" => tag(&r),
        "suppression" => suppression(&r),
        "vote" => vote(&r),
        "source" => source(&r),
        "relation" => relation(&r),
        "read_file" => read_mark(&r, "file"),
        "opened_file" => read_mark(&r, "opened"),
        "read_post" => read_post(&r),
        "pool" => pool(&r),
        "favorite_choice" => favorite_choice(&r),
        "favorite" => favorite(&r),
        // A kind from a newer GoonCave waits until this device is updated.
        _ => Ok(false),
    }
}

struct Record<'a> {
    tx: &'a Connection,
    device: &'a Device,
    kind: &'a str,
    key: &'a [String],
    /// `None` when the record was deleted.
    data: Option<&'a Value>,
}

impl Record<'_> {
    fn part(&self, i: usize) -> Result<&str> {
        self.key.get(i).map(String::as_str).ok_or_else(|| {
            Error::Remote(format!("A {} sync record has an invalid key.", self.kind))
        })
    }

    /// The `(id, path)` of every local copy of the file `sha`, oldest first.
    fn copies(&self, sha: &str) -> &[(String, String)] {
        self.device.files.get(sha).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Calls `upsert` with the data, or `delete` when the record was deleted, for every local
    /// copy of the file the key starts with. A record of a file this device lacks waits.
    fn each_copy(
        &self,
        mut upsert: impl FnMut(&str, &Value) -> Result<()>,
        mut delete: impl FnMut(&str) -> Result<()>,
    ) -> Result<bool> {
        let files = self.copies(self.part(0)?);
        for (id, _) in files {
            match self.data {
                Some(d) => upsert(id, d)?,
                None => delete(id)?,
            }
        }
        Ok(!files.is_empty() || self.data.is_none())
    }
}

fn site(r: &Record, freed: &mut Vec<String>) -> Result<bool> {
    let (tx, data) = (r.tx, r.data);
    // A site added by hand here takes the preset key another device knows it by.
    let local = r.device.sites.local_id(r.part(0)?).or_else(|| {
        let base = data?.get("baseUrl")?.as_str()?;
        data?.get("presetKey")?.as_str()?;
        r.device
            .sites
            .0
            .iter()
            .find(|s| s.base == base && s.preset.is_none())
            .map(|s| s.id.clone())
    });
    if let Some(d) = data {
        crate::boorus::validate(d, true)?;
        if maybe_text(d, "presetKey")?.is_some_and(|key| key.len() > 100) {
            return Err(Error::Remote(
                "A site sync record has an invalid presetKey.".into(),
            ));
        }
    }
    match (data, local) {
        // This device cannot ask what to do with downloaded posts, so it keeps them.
        (None, Some(id)) => {
            if let Some(removed) = crate::site_removal::remove_site(tx, &id, false)? {
                freed.extend(removed.thumbnails);
            }
        }
        (None, None) => {}
        // The folder may be written by anyone holding its password: credentials saved
        // here never follow a site to another address or engine.
        (Some(d), Some(id)) => {
            tx.execute(&format!("UPDATE user_booru_sites SET name = ?1, enabled = ?2, sort_order = ?3,
                username = CASE WHEN base_url = ?4 AND engine = ?5 THEN username END,
                api_key = CASE WHEN base_url = ?4 AND engine = ?5 THEN api_key END,
                session_cookie = CASE WHEN base_url = ?4 AND engine = ?5 THEN session_cookie END,
                is_preset = CASE WHEN preset_key IS NULL AND ?7 IS NOT NULL THEN ?8 ELSE is_preset END,
                preset_key = coalesce(preset_key, ?7),
                base_url = ?4, engine = ?5, updated_at = {NOW} WHERE id = ?6"),
                params![text(d, "name")?, flag(d, "enabled")?, number(d, "sortOrder")?, text(d, "baseUrl")?, text(d, "engine")?, id,
                    maybe_text(d, "presetKey")?, flag(d, "isPreset")?])?;
            tx.execute_batch(crate::favorite_library::ADOPT_PRESET_KEYS)?;
        }
        (Some(d), None) => {
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM user_booru_sites WHERE user_id = ?1",
                [OWNER_ID],
                |r| r.get(0),
            )?;
            if count >= crate::boorus::MAX_SITES as i64 {
                return Err(Error::Remote(format!(
                    "This device already has {} booru sites.",
                    crate::boorus::MAX_SITES
                )));
            }
            tx.execute(&format!("INSERT INTO user_booru_sites (id, user_id, name, engine, base_url, is_preset, preset_key, enabled, sort_order, created_at, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, {NOW}, {NOW})"),
                params![uuid::Uuid::new_v4().to_string(), OWNER_ID, text(d, "name")?, text(d, "engine")?, text(d, "baseUrl")?,
                    flag(d, "isPreset")?, maybe_text(d, "presetKey")?, flag(d, "enabled")?, number(d, "sortOrder")?])?;
        }
    }
    Ok(true)
}

fn setting(r: &Record) -> Result<bool> {
    let name = r.part(0)?;
    if !SHARED_SETTINGS.contains(&name) {
        return Ok(false);
    }
    let policy = name == crate::duplicate_policy::SETTINGS_KEY;
    match r.data {
        Some(d) => {
            let mut value = field(d, "value")?.clone();
            if policy {
                preferred_sites(&mut value, |token| r.device.sites.local_token(token));
            }
            write_setting(r.tx, name, &value)?;
        }
        None => {
            r.tx.execute(
                "DELETE FROM user_settings WHERE user_id = ?1 AND key = ?2",
                params![OWNER_ID, name],
            )?;
        }
    }
    // Another device chose how matching images are handled; apply it here too.
    if policy {
        crate::duplicate_policy::request(r.tx, "sync-settings-changed")?;
    }
    Ok(true)
}

fn alias(r: &Record) -> Result<bool> {
    match r.data {
        Some(d) => {
            r.tx.execute("INSERT INTO tag_aliases (antecedent, consequent, source) VALUES (?1, ?2, 'custom')
                ON CONFLICT(antecedent) DO UPDATE SET consequent = excluded.consequent, source = 'custom'",
                params![r.part(0)?, text(d, "consequent")?])?;
        }
        None => {
            r.tx.execute(
                "DELETE FROM tag_aliases WHERE antecedent = ?1 AND source = 'custom'",
                [r.part(0)?],
            )?;
        }
    }
    Ok(true)
}

fn wd14(r: &Record) -> Result<bool> {
    // A result is a cache that local copies may still point at; only new results arrive.
    if let Some(d) = r.data {
        r.tx.execute(&format!("INSERT INTO wd14_results (sha256, model, results, updated_at) VALUES (?1, ?2, ?3, {NOW})
            ON CONFLICT(sha256, model) DO UPDATE SET results = excluded.results, updated_at = excluded.updated_at
            WHERE wd14_results.results <> excluded.results"),
            params![r.part(0)?, r.part(1)?, text(d, "results")?])?;
    }
    Ok(true)
}

fn trash(r: &Record) -> Result<bool> {
    let Some(d) = r.data else {
        r.tx.execute("DELETE FROM trash WHERE sha256 = ?1", [r.part(0)?])?;
        return Ok(true);
    };
    let at = text(d, "trashedAt")?;
    // A malformed time would compare as already expired and purge the file.
    let valid: bool =
        r.tx.query_row(
            "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', ?1) = ?1",
            [&at],
            |r| r.get::<_, Option<bool>>(0),
        )?
        .unwrap_or(false);
    if !valid {
        return Err(Error::Remote(format!(
            "The trash sync record has an invalid time: {at}"
        )));
    }
    r.tx.execute(
        "INSERT INTO trash (sha256, trashed_at) VALUES (?1, ?2)
        ON CONFLICT(sha256) DO UPDATE SET trashed_at = excluded.trashed_at",
        params![r.part(0)?, at],
    )?;
    Ok(true)
}

/// A file this device lacks is shown from its metadata until its original is fetched, once
/// the folder or a booru has the original; before that, a tile could not open.
fn file(r: &Record) -> Result<bool> {
    let sha = r.part(0)?;
    let here = r.device.files.contains_key(sha);
    match r.data {
        None => Ok(here),
        Some(d) if !here => {
            if !r.device.reachable.contains(sha) {
                return Ok(false);
            }
            crate::originals::add_remote(r.tx, sha, d)
        }
        // The latest time the content was added on purpose wins; without one, the oldest
        // date does. Either way every device converges on one Gallery order.
        Some(d) => {
            if let Some(at) = crate::originals::raised_at(sha, d)? {
                r.tx.execute(
                    "UPDATE files SET raised_at = ?2, gallery_at = ?2 WHERE sha256 = ?1
                     AND NOT EXISTS (SELECT 1 FROM files r WHERE r.sha256 = ?1 AND r.raised_at >= ?2)",
                    params![sha, at],
                )?;
            }
            if let Some(at) = crate::originals::gallery_at(sha, d)? {
                r.tx.execute(
                    "UPDATE files SET gallery_at = ?2 WHERE sha256 = ?1 AND (gallery_at IS NULL OR gallery_at > ?2)
                     AND NOT EXISTS (SELECT 1 FROM files r WHERE r.sha256 = ?1 AND r.raised_at IS NOT NULL)",
                    params![sha, at],
                )?;
            }
            Ok(true)
        }
    }
}

fn tag(r: &Record) -> Result<bool> {
    let Some(source) = r.device.sites.local_token(r.part(2)?) else {
        return Ok(false);
    };
    let tag = r.part(1)?;
    r.each_copy(
        |id, d| {
            r.tx.execute(&format!("INSERT INTO file_tags (file_id, tag, canonical_tag, category, source, score, source_url, created_at, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW}, {NOW}) ON CONFLICT(file_id, tag, source) DO UPDATE SET canonical_tag = excluded.canonical_tag,
                category = excluded.category, score = excluded.score, source_url = excluded.source_url, updated_at = excluded.updated_at"),
                params![id, tag, text(d, "canonical")?, text(d, "category")?, source, maybe_real(d, "score")?, maybe_text(d, "sourceUrl")?])?;
            Ok(())
        },
        |id| {
            r.tx.execute(
                "DELETE FROM file_tags WHERE file_id = ?1 AND tag = ?2 AND source = ?3",
                params![id, tag, source],
            )?;
            Ok(())
        },
    )
}

fn suppression(r: &Record) -> Result<bool> {
    r.each_copy(
        |id, d| {
            r.tx.execute(
                "INSERT INTO file_tag_suppressions (file_id, tag, created_at) VALUES (?1, ?2, ?3)
                ON CONFLICT(file_id, tag) DO UPDATE SET created_at = excluded.created_at",
                params![id, r.part(1)?, text(d, "createdAt")?],
            )?;
            Ok(())
        },
        |id| {
            r.tx.execute(
                "DELETE FROM file_tag_suppressions WHERE file_id = ?1 AND tag = ?2",
                params![id, r.part(1)?],
            )?;
            Ok(())
        },
    )
}

fn vote(r: &Record) -> Result<bool> {
    r.each_copy(
        |id, d| {
            r.tx.execute("INSERT INTO file_votes (file_id, score, last_vote_at) VALUES (?1, ?2, ?3)
                ON CONFLICT(file_id) DO UPDATE SET score = excluded.score, last_vote_at = excluded.last_vote_at",
                params![id, number(d, "score")?, text(d, "lastVoteAt")?])?;
            Ok(())
        },
        |id| {
            r.tx.execute("DELETE FROM file_votes WHERE file_id = ?1", [id])?;
            Ok(())
        },
    )
}

fn source(r: &Record) -> Result<bool> {
    let provider = r.part(1)?;
    r.each_copy(
        |id, d| {
            let completed = maybe_text(d, "completedAt")?;
            let exists: bool = r.tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM provider_runs WHERE file_id = ?1 AND provider = ?2 AND status = 'COMPLETED'
                   AND completed_at IS ?3 AND created_at = ?4)",
                params![id, provider, completed, text(d, "createdAt")?], |r| r.get(0))?;
            if !exists {
                r.tx.execute("INSERT INTO provider_runs (id, file_id, provider, status, cached_hit, score, source_url, thumb_url, results, created_at, completed_at)
                    VALUES (?1, ?2, ?3, 'COMPLETED', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![uuid::Uuid::new_v4().to_string(), id, provider, flag(d, "cachedHit")?, maybe_real(d, "score")?,
                        maybe_text(d, "sourceUrl")?, maybe_text(d, "thumbUrl")?, maybe_text(d, "results")?, text(d, "createdAt")?, completed])?;
            }
            Ok(())
        },
        |id| {
            r.tx.execute("DELETE FROM provider_runs WHERE file_id = ?1 AND provider = ?2 AND status = 'COMPLETED'", params![id, provider])?;
            Ok(())
        },
    )
}

fn relation(r: &Record) -> Result<bool> {
    let Some(source) = r.device.sites.local_token(r.part(1)?) else {
        return Ok(false);
    };
    r.each_copy(
        |id, d| {
            r.tx.execute(&format!("INSERT INTO file_post_relations (file_id, source, remote_id, parent_id, has_children, pool_ids, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, {NOW}) ON CONFLICT(file_id, source) DO UPDATE SET remote_id = excluded.remote_id,
                parent_id = excluded.parent_id, has_children = excluded.has_children, pool_ids = excluded.pool_ids, updated_at = excluded.updated_at"),
                params![id, source, text(d, "remoteId")?, maybe_text(d, "parentId")?, flag(d, "hasChildren")?, maybe_text(d, "poolIds")?])?;
            Ok(())
        },
        |id| {
            r.tx.execute(
                "DELETE FROM file_post_relations WHERE file_id = ?1 AND source = ?2",
                params![id, source],
            )?;
            Ok(())
        },
    )
}

/// A read mark of a file, in the `read_marks` scope `mark`.
fn read_mark(r: &Record, mark: &str) -> Result<bool> {
    let items: Vec<String> = r
        .copies(r.part(0)?)
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    write_read_marks(r, mark, &items)
}

fn read_post(r: &Record) -> Result<bool> {
    let Some(site) = r.device.sites.post_site(r.part(0)?) else {
        return Ok(false);
    };
    write_read_marks(r, "post", &[format!("{site}:{}", r.part(1)?)])
}

fn write_read_marks(r: &Record, scope: &str, items: &[String]) -> Result<bool> {
    for item in items {
        match r.data {
            Some(d) => {
                // The copy comes from another device: History keeps it only if it is a post.
                let post = d.get("post").and_then(|post| {
                    let (site, remote) = item.split_once(':')?;
                    crate::read_history::snapshot(&[], site, remote, post)
                });
                r.tx.execute("INSERT INTO read_marks (scope, item_key, user_id, read_at, post) VALUES (?1, ?2, ?3, ?4, ?5)
                    ON CONFLICT(scope, item_key, user_id) DO UPDATE SET read_at = excluded.read_at,
                      post = COALESCE(excluded.post, read_marks.post)",
                    params![scope, item, OWNER_ID, text(d, "readAt")?, post])?;
            }
            None => {
                r.tx.execute(
                    "DELETE FROM read_marks WHERE scope = ?1 AND item_key = ?2 AND user_id = ?3",
                    params![scope, item, OWNER_ID],
                )?;
            }
        }
    }
    Ok(!items.is_empty() || r.data.is_none())
}

fn pool(r: &Record) -> Result<bool> {
    use crate::subscription_store as store;
    let Some(site) = r.device.sites.post_site(r.part(0)?) else {
        return Ok(false);
    };
    let pool_id = r.part(1)?;
    let mut pools = store::pools(r.tx)?;
    let position = pools
        .iter()
        .position(|p| p.site_id == site && p.pool_id == pool_id);
    match (r.data, position) {
        (Some(d), _) => {
            let followed = followed_pool(d, &site, pool_id)?;
            match position {
                Some(i) => pools[i] = followed,
                None if pools.len() >= store::MAX_POOLS => {
                    return Err(Error::Remote(format!(
                        "This device already follows {} pools.",
                        store::MAX_POOLS
                    )))
                }
                None => pools.push(followed),
            }
        }
        (None, Some(i)) => {
            pools.remove(i);
        }
        (None, None) => return Ok(true),
    }
    store::save_pools(r.tx, &pools)?;
    Ok(true)
}

fn followed_pool(
    data: &Value,
    site: &str,
    pool_id: &str,
) -> Result<crate::subscription_store::PoolSubscription> {
    let invalid = || Error::Remote("A pool sync record is invalid.".into());
    let mut d = data.clone();
    d["siteId"] = json!(site);
    d["poolId"] = json!(pool_id);
    let followed: crate::subscription_store::PoolSubscription =
        serde_json::from_value(d).map_err(|_| invalid())?;
    crate::booru_engines::id(&json!(pool_id)).map_err(|_| invalid())?;
    if let Some(cover) = &followed.cover_url {
        crate::booru_http::url(cover).map_err(|_| invalid())?;
    }
    Ok(followed)
}

fn favorite_choice(r: &Record) -> Result<bool> {
    let Some(site) = r.device.sites.post_site(r.part(0)?) else {
        return Ok(false);
    };
    let Some(d) = r.data else {
        r.tx.execute(
            "DELETE FROM favorite_choices WHERE user_id = ?1 AND site_id = ?2 AND remote_id = ?3",
            params![OWNER_ID, site, r.part(1)?],
        )?;
        return Ok(true);
    };
    let at = chosen_at(d).ok_or_else(|| {
        Error::Remote("A favorite_choice sync record has an invalid changedAt.".into())
    })?;
    crate::favorites::take_choice(r.tx, &site, r.part(1)?, text(d, "choice")?, at)?;
    Ok(true)
}

fn favorite(r: &Record) -> Result<bool> {
    let Some(provider) = r.device.sites.local_token(r.part(0)?) else {
        return Ok(false);
    };
    let Some(d) = r.data else {
        r.tx.execute(
            "DELETE FROM favorite_items WHERE user_id = ?1 AND provider = ?2 AND remote_id = ?3",
            params![OWNER_ID, provider, r.part(1)?],
        )?;
        return Ok(true);
    };
    // A favorite points at a local file; until this device has it, the favorites sync
    // downloads it or the record waits. One whose device had no file names none, and
    // holds nothing to apply until that device finds the file and shares it again.
    let Some(sha) = maybe_text(d, "sha256")? else {
        return Ok(true);
    };
    let Some((_, path)) = r.copies(sha).first() else {
        return Ok(false);
    };
    r.tx.execute(&format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, file_url, created_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW}) ON CONFLICT(user_id, provider, remote_id) DO UPDATE SET file_path = excluded.file_path,
        source_url = excluded.source_url, file_url = excluded.file_url, created_at = excluded.created_at, updated_at = excluded.updated_at"),
        params![OWNER_ID, provider, r.part(1)?, path, maybe_text(d, "sourceUrl")?, maybe_text(d, "fileUrl")?, text(d, "createdAt")?])?;
    Ok(true)
}

fn field<'a>(data: &'a Value, name: &str) -> Result<&'a Value> {
    data.get(name)
        .ok_or_else(|| Error::Remote(format!("A sync record lacks {name}.")))
}

fn text<'a>(data: &'a Value, name: &str) -> Result<&'a str> {
    field(data, name)?
        .as_str()
        .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}.")))
}

fn maybe_text<'a>(data: &'a Value, name: &str) -> Result<Option<&'a str>> {
    match field(data, name)? {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => Err(Error::Remote(format!(
            "A sync record has an invalid {name}."
        ))),
    }
}

fn number(data: &Value, name: &str) -> Result<i64> {
    field(data, name)?
        .as_i64()
        .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}.")))
}

fn maybe_real(data: &Value, name: &str) -> Result<Option<f64>> {
    match field(data, name)? {
        Value::Null => Ok(None),
        value => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}."))),
    }
}

fn flag(data: &Value, name: &str) -> Result<bool> {
    field(data, name)?
        .as_bool()
        .ok_or_else(|| Error::Remote(format!("A sync record has an invalid {name}.")))
}

#[cfg(test)]
mod tests {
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
        async fn apply(
            &self,
            kind: &str,
            key: &[&str],
            data: Option<Value>,
        ) -> crate::Result<bool> {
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
        assert!(here
            .apply("source", &[&sha, "SAUCENAO"], None)
            .await
            .unwrap());
        assert_eq!(here.value(count).await.as_deref(), Some("0"));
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
}
