//! Applying a confirmed run: keeping one copy of each group and removing the others, on disk and on the sites.

use super::*;

pub(super) fn active_apply(c: &Connection) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM duplicate_policy_runs WHERE user_id = ?1 AND kind = 'apply' AND status = 'running')",
        [OWNER_ID], |r| r.get(0))?)
}

/// Records an apply run of `preview` and executes it to the end.
pub(super) async fn apply(
    db: &Database,
    preview: String,
    reason: String,
) -> Result<std::result::Result<(), Refusal>> {
    let started = db
        .call(move |c| {
            let transaction = c.transaction()?;
            let (run, policy) = match confirmable(&transaction, &preview)? {
                Ok(found) => found,
                Err(_) => return Ok(Err(Refusal::Conflict)),
            };
            if active_apply(&transaction)? {
                return Ok(Err(Refusal::Busy));
            }
            let id = create_run(&transaction, "apply", &policy, &reason)?;
            // A preview is applied once: a second confirmation of the same id must plan afresh.
            update_run(
                &transaction,
                &preview,
                json!({"status": "completed", "completed_at": now()}),
            )?;
            let actions: Vec<Planned> = run["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| Planned {
                    group: a["groupKey"].as_str().unwrap_or_default().to_owned(),
                    kind: match a["kind"].as_str() {
                        Some("add_favorite") => "add_favorite",
                        Some("confirm_favorite") => "confirm_favorite",
                        Some("remove_favorite") => "remove_favorite",
                        Some("reuse_file") => "reuse_file",
                        Some("delete_file") => "delete_file",
                        _ => "attention",
                    },
                    provider: a["provider"].as_str().map(str::to_owned),
                    remote_id: a["remoteId"].as_str().map(str::to_owned),
                    file_id: a["fileId"].as_str().map(str::to_owned),
                    file_name: a["fileName"].as_str().map(str::to_owned),
                    message: a["message"].as_str().unwrap_or_default().to_owned(),
                })
                .collect();
            let attention = run["counts"]["needsAttention"].as_i64().unwrap_or(0);
            let total = run["totalGroups"].as_i64().unwrap_or(0);
            add_actions(&transaction, &id, &actions)?;
            update_run(
                &transaction,
                &id,
                json!({"total_groups": total, "needs_attention": attention}),
            )?;
            transaction.commit()?;
            Ok(Ok(id))
        })
        .await?;
    let id = match started {
        Ok(id) => id,
        Err(refusal) => return Ok(Err(refusal)),
    };
    if let Err(error) = execute(db, &id).await {
        let run = id.clone();
        db.call(move |c| {
            update_run(
                c,
                &run,
                json!({"status": "failed", "error": error.to_string(), "completed_at": now()}),
            )
        })
        .await?;
    }
    Ok(Ok(()))
}

pub(super) async fn site_for(db: &Database, provider: &str) -> Result<Site> {
    boorus::sites(db)
        .await?
        .into_iter()
        .find(|s| remote::provider(s) == provider)
        .ok_or_else(|| Error::Invalid(format!("Unknown booru provider: {provider}")))
}

pub(super) async fn act(
    db: &Database,
    kind: &str,
    provider: Option<String>,
    remote_id: Option<String>,
    file_id: Option<String>,
    canonical: Option<String>,
    kept: Option<String>,
) -> Result<()> {
    let target = || Error::Invalid("The action is missing its target.".into());
    match kind {
        "add_favorite" | "confirm_favorite" => {
            let (provider, id, path) = (
                provider.ok_or_else(target)?,
                remote_id.ok_or_else(target)?,
                canonical.ok_or_else(target)?,
            );
            let site = site_for(db, &provider).await?;
            let _guard = db.favorites.writes.lock().await;
            refuse_removed(db, &site, &id).await?;
            crate::boorus::access::favorite(db, &Transport::default(), &site, &id, true).await?;
            crate::subscription_feed::set_favorited(db, &site.id, &id, true).await?;
            db.favorites.mark_removed(provider.clone(), &id, false)?;
            let source = booru_engines::post_url(&site, &id)?;
            db.call(move |c| {
                c.execute(&format!("INSERT INTO favorite_items (user_id, provider, remote_id, file_path, source_url, file_url, created_at, updated_at)
                    VALUES (?1, ?2, ?3, ?4, ?5, NULL, {now}, {now}) ON CONFLICT(user_id, provider, remote_id)
                    DO UPDATE SET file_path = excluded.file_path, source_url = excluded.source_url, updated_at = excluded.updated_at", now = library::NOW),
                    params![OWNER_ID, provider, id, path, source])?;
                Ok(())
            }).await
        }
        "reuse_file" => {
            if provider.is_none() && remote_id.is_none() {
                return Ok(());
            }
            let (provider, id, path) = (
                provider.ok_or_else(target)?,
                remote_id.ok_or_else(target)?,
                canonical.ok_or_else(target)?,
            );
            let site = boorus::sites(db)
                .await?
                .into_iter()
                .find(|s| remote::provider(s) == provider);
            let _guard = db.favorites.writes.lock().await;
            // Its link must stay on the file that removing it again deletes.
            if let Some(site) = site {
                refuse_removed(db, &site, &id).await?;
            }
            db.call(move |c| {
                c.execute(&format!("UPDATE favorite_items SET file_path = ?1, updated_at = {} WHERE user_id = ?2 AND provider = ?3 AND remote_id = ?4", library::NOW),
                    params![path, OWNER_ID, provider, id])?;
                Ok(())
            }).await
        }
        "remove_favorite" => {
            let (provider, id) = (provider.ok_or_else(target)?, remote_id.ok_or_else(target)?);
            let site = site_for(db, &provider).await?;
            let _guard = db.favorites.writes.lock().await;
            crate::boorus::access::favorite(db, &Transport::default(), &site, &id, false).await?;
            crate::subscription_feed::set_favorited(db, &site.id, &id, false).await?;
            db.favorites.mark_removed(provider.clone(), &id, true)?;
            let site = site.id.clone();
            db.call(move |c| {
                c.execute("DELETE FROM favorite_items WHERE user_id = ?1 AND provider = ?2 AND remote_id = ?3", params![OWNER_ID, provider, id])?;
                crate::favorites::decline(c, &site, &id, true)
            }).await
        }
        "delete_file" => {
            delete_copy(db, file_id.ok_or_else(target)?, kept.ok_or_else(target)?).await
        }
        _ => Ok(()),
    }
}

/// Gives every row with `kept`'s content the earliest Gallery date among `kept` and `copies`.
pub(crate) fn keep_oldest_place(c: &Connection, kept: &str, copies: &[String]) -> Result<()> {
    let ids = json!([&[kept.to_owned()], copies].concat()).to_string();
    c.execute(
        "UPDATE files SET gallery_at = (SELECT MIN(gallery_at) FROM files WHERE id IN (SELECT value FROM json_each(?2)))
         WHERE sha256 = (SELECT sha256 FROM files WHERE id = ?1)
           AND gallery_at > (SELECT MIN(gallery_at) FROM files WHERE id IN (SELECT value FROM json_each(?2)))",
        params![kept, ids],
    )?;
    Ok(())
}

/// The path of the file a group keeps, or `None` when it can no longer stand in for the copies:
/// it was forgotten, moved to the trash, waits to be deleted, or its original left this device
/// since the plan.
pub(super) async fn kept_path(db: &Database, id: String) -> Result<Option<String>> {
    let record: Option<(String, String)> = db
        .call(move |c| {
            Ok(c.query_row(
                &format!("SELECT f.path, folders.path FROM files f JOIN library_folders folders ON folders.id = f.folder_id
                 WHERE f.id = ?1 AND folders.type = 'LOCAL' AND f.location_type = 'LOCAL'
                   AND f.sha256 NOT IN (SELECT sha256 FROM trash) AND NOT {}", crate::favorites::AWAITS_DELETION),
                params![id, OWNER_ID],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
        .await?;
    let Some((path, folder)) = record else {
        return Ok(None);
    };
    let found = match db
        .library()
        .resolve_file(Path::new(&folder), Path::new(&path))
    {
        Ok(file) => tokio::fs::metadata(&file).await.map_err(Error::from),
        Err(error) => Err(error),
    };
    match found {
        Ok(metadata) => Ok(metadata.is_file().then_some(path)),
        // One unreadable file must not stop the run for the other groups.
        Err(error) => {
            eprintln!("Cannot open the file a duplicate group keeps: {error}");
            Ok(None)
        }
    }
}

/// Deletes a redundant copy and its row. A copy that a favorite still points at is kept, and so
/// is every copy once the file that replaces them is gone.
pub(super) async fn delete_copy(db: &Database, id: String, kept: String) -> Result<()> {
    // A favorites import links files it finds on disk; it must not link this one meanwhile.
    let _guard = db.favorites.writes.lock().await;
    if kept_path(db, kept).await?.is_none() {
        return Err(Error::Invalid(
            "The file to keep is no longer available".into(),
        ));
    }
    let lookup = id.clone();
    let record: Option<(String, String, bool)> = db.call(move |c| {
        Ok(c.query_row(
            "SELECT f.path, folders.path, EXISTS(SELECT 1 FROM favorite_items fav WHERE fav.user_id = folders.user_id AND fav.file_path = f.path)
             FROM files f JOIN library_folders folders ON folders.id = f.folder_id WHERE f.id = ?1 AND folders.type = 'LOCAL' AND f.location_type = 'LOCAL'",
            [lookup], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?)
    }).await?;
    let refused = || Error::Invalid("File is still referenced or could not be deleted".into());
    let Some((path, folder, referenced)) = record else {
        return Err(refused());
    };
    if referenced {
        return Err(refused());
    }
    let path = db
        .library()
        .resolve_file(Path::new(&folder), Path::new(&path))?;
    match tokio::fs::remove_file(&path).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            eprintln!("Cannot delete duplicate {}: {error}", path.display());
            return Err(refused());
        }
    }
    let orphans = db
        .call(move |c| crate::originals::forget_deleted(c, &[id]))
        .await?;
    library::remove_thumbnails(&db.library().thumbnails, orphans).await;
    Ok(())
}

pub(super) async fn execute(db: &Database, id: &str) -> Result<()> {
    let run_id = id.to_owned();
    let run = db
        .call(move |c| run_json(c, "id = ?2", &run_id))
        .await?
        .ok_or_else(|| Error::Storage("The duplicate run was not saved.".into()))?;
    let actions = run["actions"].as_array().cloned().unwrap_or_default();
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for action in actions {
        let key = action["groupKey"].as_str().unwrap_or_default().to_owned();
        match groups.last_mut() {
            Some((last, bucket)) if *last == key => bucket.push(action),
            _ => groups.push((key, vec![action])),
        }
    }
    let mark = |action: String, status: &'static str, message: Option<String>| async move {
        db.call(move |c| {
            match message {
                Some(m) => c.execute(&format!("UPDATE duplicate_policy_actions SET status = ?1, message = ?2, updated_at = {} WHERE id = ?3", library::NOW), params![status, m, action])?,
                None => c.execute(&format!("UPDATE duplicate_policy_actions SET status = ?1, updated_at = {} WHERE id = ?2", library::NOW), params![status, action])?,
            };
            Ok(())
        }).await
    };
    let mut processed = 0i64;
    // One entry per distinct reason: the first action it stopped and how many it stopped.
    let mut failures: Vec<(String, String, usize)> = Vec::new();
    let mut done = json!({"added": 0, "removed": 0, "reused": 0, "deleted": 0});
    for (_, actions) in groups {
        let text = |a: &Value, key: &str| a[key].as_str().map(str::to_owned);
        if actions.iter().any(|a| a["kind"] == "attention") {
            for action in &actions {
                mark(text(action, "id").unwrap_or_default(), "skipped", None).await?;
            }
            processed += 1;
            continue;
        }
        let kept = actions
            .iter()
            .find(|a| a["kind"] == "reuse_file" && a["provider"].is_null())
            .and_then(|a| text(a, "fileId"));
        let canonical = match kept.clone() {
            Some(file) => kept_path(db, file).await?,
            None => None,
        };
        if kept.is_some() && canonical.is_none() {
            for action in &actions {
                let message = text(action, "message").unwrap_or_default();
                mark(
                    text(action, "id").unwrap_or_default(),
                    "skipped",
                    Some(format!(
                        "{message} Skipped: the file to keep is no longer available."
                    )),
                )
                .await?;
            }
            processed += 1;
            continue;
        }
        // The kept copy is the largest, which often arrived last: it takes the Gallery place of
        // the oldest copy, so a merge never moves the picture to the top.
        let deleted: Vec<String> = actions
            .iter()
            .filter(|a| a["kind"] == "delete_file")
            .filter_map(|a| text(a, "fileId"))
            .collect();
        if let (Some(kept), false) = (kept.clone(), deleted.is_empty()) {
            db.call(move |c| keep_oldest_place(c, &kept, &deleted))
                .await?;
        }
        let mut failed = false;
        for action in &actions {
            let kind = action["kind"].as_str().unwrap_or_default();
            let (action_id, message) = (
                text(action, "id").unwrap_or_default(),
                text(action, "message").unwrap_or_default(),
            );
            if failed && matches!(kind, "remove_favorite" | "delete_file") {
                mark(
                    action_id,
                    "skipped",
                    Some(format!("{message} Skipped after an earlier failure.")),
                )
                .await?;
                continue;
            }
            match act(
                db,
                kind,
                text(action, "provider"),
                text(action, "remoteId"),
                text(action, "fileId"),
                canonical.clone(),
                kept.clone(),
            )
            .await
            {
                Ok(()) => {
                    mark(action_id, "completed", None).await?;
                    let counter = match kind {
                        "add_favorite" => "added",
                        "remove_favorite" => "removed",
                        "reuse_file" => "reused",
                        "delete_file" => "deleted",
                        _ => "",
                    };
                    if let Some(n) = done.get_mut(counter) {
                        *n = json!(n.as_i64().unwrap_or(0) + 1);
                    }
                }
                // A post the site deleted has no favorite to keep; the copies still merge.
                Err(Error::Gone(reason)) if matches!(kind, "add_favorite" | "confirm_favorite") => {
                    mark(action_id, "skipped", Some(format!("{message} {reason}"))).await?;
                }
                Err(error) => {
                    failed = true;
                    let reason = error.to_string();
                    match failures.iter_mut().find(|(r, _, _)| *r == reason) {
                        Some((_, _, count)) => *count += 1,
                        None => failures.push((reason.clone(), message.clone(), 1)),
                    }
                    mark(action_id, "failed", Some(format!("{message} {reason}"))).await?;
                }
            }
        }
        processed += 1;
        let (run, mut patch) = (id.to_owned(), done.clone());
        patch["processed_groups"] = json!(processed);
        db.call(move |c| update_run(c, &run, patch)).await?;
    }
    let (run, mut patch) = (id.to_owned(), done);
    patch["status"] = json!(if failures.is_empty() {
        "completed"
    } else {
        "partial"
    });
    patch["processed_groups"] = json!(processed);
    patch["error"] = if failures.is_empty() {
        Value::Null
    } else {
        let lines: Vec<String> = failures
            .iter()
            .map(|(reason, first, count)| {
                let first = first.trim_end_matches('.');
                match count {
                    1 => format!("{first}: {reason}"),
                    n => format!("{first}, and {} more like it: {reason}", n - 1),
                }
            })
            .collect();
        json!(lines.join(" "))
    };
    patch["completed_at"] = json!(now());
    db.call(move |c| update_run(c, &run, patch)).await
}
