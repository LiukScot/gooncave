//! Planning a run: which copy of each group stays and what happens to the others.

use super::*;

pub(super) fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// Minimum match score for a reverse-image result to count as the file's source.
pub(super) fn threshold(provider: &str) -> f64 {
    match provider {
        "SAUCENAO" => 90.0,
        "FLUFFLE" => 95.0,
        _ => 0.0,
    }
}

pub(super) struct Favorite {
    provider: String,
    remote_id: String,
    file_path: String,
}

/// Refuses to touch a favorite removed since the plan. Call it with the favorites lock held.
pub(super) async fn refuse_removed(db: &Database, site: &Site, id: &str) -> Result<()> {
    let (site, id) = (site.id.clone(), id.to_owned());
    if db
        .call(move |c| crate::favorites::removed(c, &site, &id))
        .await?
    {
        // An error, so the group's other favorites and copies stay until the next plan.
        return Err(Error::Invalid(
            "This favorite was removed, so the rest of its group was left unchanged.".into(),
        ));
    }
    Ok(())
}

pub(super) fn plan_group(
    c: &Connection,
    group: &Value,
    policy: &Policy,
    sites: &[Site],
) -> Result<Vec<Planned>> {
    let key = group["key"].as_str().unwrap_or_default().to_owned();
    let mut files: Vec<&Value> = group["files"].as_array().into_iter().flatten().collect();
    // Removing the favorite again deletes a file that waits for it. If that file had replaced its
    // copies, the last one would go with it.
    let mut awaits = c.prepare(&format!(
        "SELECT 1 FROM files f WHERE f.path = ?1 AND {}",
        crate::favorites::AWAITS_DELETION
    ))?;
    let mut kept = Vec::new();
    for file in files {
        if !awaits.exists(params![file["path"].as_str(), OWNER_ID])? {
            kept.push(file);
        }
    }
    files = kept;
    if files.len() < 2 {
        return Ok(Vec::new());
    }
    if let Some(planned) = matched_from_thumbnail(&key, &files) {
        return Ok(vec![planned]);
    }
    let area = |f: &Value| f["width"].as_i64().unwrap_or(0) * f["height"].as_i64().unwrap_or(0);
    files.sort_by(|a, b| {
        area(b)
            .cmp(&area(a))
            .then(b["sizeBytes"].as_i64().cmp(&a["sizeBytes"].as_i64()))
            .then(a["path"].as_str().cmp(&b["path"].as_str()))
    });
    let Some(canonical) = files.first() else {
        return Ok(Vec::new());
    };
    let canonical_id = canonical["id"].as_str().map(str::to_owned);
    let canonical_path = canonical["path"].as_str().unwrap_or_default().to_owned();
    let canonical_name = Some(base_name(&canonical_path));
    let mut existing = Vec::new();
    let mut statement = c.prepare("SELECT provider, remote_id, file_path FROM favorite_items WHERE user_id = ?1 AND file_path = ?2 ORDER BY updated_at DESC")?;
    for file in &files {
        let rows = statement.query_map(params![OWNER_ID, file["path"].as_str()], |r| {
            Ok(Favorite {
                provider: r.get(0)?,
                remote_id: r.get(1)?,
                file_path: r.get(2)?,
            })
        })?;
        existing.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
    }

    let mut matches: Vec<(String, String, bool)> = existing
        .iter()
        .map(|f| (f.provider.clone(), f.remote_id.clone(), true))
        .collect();
    // `boorus::sites` lists sites in their saved order, which decides a URL two sites could claim.
    let ordered: Vec<&Site> = sites.iter().filter(|s| s.enabled).collect();
    for file in &files {
        for run in file["providers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, run)| run)
        {
            if run["status"] != "COMPLETED" {
                continue;
            }
            let provider = run["provider"].as_str().unwrap_or_default();
            let fallback = vec![json!({"sourceUrl": run["sourceUrl"], "score": run["score"]})];
            let candidates = run["results"]
                .as_array()
                .filter(|r| !r.is_empty())
                .unwrap_or(&fallback);
            for candidate in candidates {
                let Some(score) = candidate["score"].as_f64().filter(|s| s.is_finite()) else {
                    continue;
                };
                if score < threshold(provider) {
                    continue;
                }
                let Some(url) = candidate["sourceUrl"].as_str() else {
                    continue;
                };
                let Some((site, id)) = ordered
                    .iter()
                    .find_map(|s| crate::source_store::candidate(s, url).map(|id| (*s, id)))
                else {
                    continue;
                };
                let provider = remote::provider(site);
                if !matches.iter().any(|(p, r, _)| *p == provider && *r == id)
                    && !crate::favorites::removed(c, &site.id, &id)?
                {
                    matches.push((provider, id, false));
                }
            }
        }
    }

    let planned = |kind,
                   provider: Option<&str>,
                   remote_id: Option<&str>,
                   file_id: Option<String>,
                   file_name: Option<String>,
                   message: String| Planned {
        group: key.clone(),
        kind,
        provider: provider.map(str::to_owned),
        remote_id: remote_id.map(str::to_owned),
        file_id,
        file_name,
        message,
    };
    let site_name = |provider: &str| {
        sites
            .iter()
            .find(|s| remote::provider(s) == provider)
            .map_or_else(|| provider.to_owned(), |s| s.name.clone())
    };
    let desired: Vec<&(String, String, bool)> =
        matches.iter().filter(|(p, _, _)| policy.keeps(p)).collect();
    if policy.style == "preferred_only" && desired.is_empty() {
        return Ok(vec![planned("attention", None, None, canonical_id, canonical_name,
            "No matching favorite that was not removed was found on an allowed provider; this group will stay unchanged.".into())]);
    }
    let name = canonical_name.clone().unwrap_or_default();
    let mut actions = vec![planned(
        "reuse_file",
        None,
        None,
        canonical_id.clone(),
        canonical_name.clone(),
        format!("Use {name} as the shared local file."),
    )];
    let removes_existing =
        policy.style == "preferred_only" && existing.iter().any(|f| !policy.keeps(&f.provider));
    for (provider, id, exists) in desired {
        if *exists && !removes_existing {
            continue;
        }
        actions.push(planned(
            if *exists {
                "confirm_favorite"
            } else {
                "add_favorite"
            },
            Some(provider),
            Some(id),
            canonical_id.clone(),
            canonical_name.clone(),
            if *exists {
                format!("Confirm {} post {id} is favorited.", site_name(provider))
            } else {
                format!("Add {} post {id} to favorites.", site_name(provider))
            },
        ));
    }
    for favorite in &existing {
        if policy.keeps(&favorite.provider) && favorite.file_path != canonical_path {
            actions.push(planned(
                "reuse_file",
                Some(&favorite.provider),
                Some(&favorite.remote_id),
                canonical_id.clone(),
                canonical_name.clone(),
                format!(
                    "Reuse {name} for {} post {}.",
                    site_name(&favorite.provider),
                    favorite.remote_id
                ),
            ));
        }
    }
    if policy.style == "preferred_only" {
        for favorite in existing.iter().filter(|f| !policy.keeps(&f.provider)) {
            actions.push(planned(
                "remove_favorite",
                Some(&favorite.provider),
                Some(&favorite.remote_id),
                None,
                None,
                format!(
                    "Remove {} post {} from favorites.",
                    site_name(&favorite.provider),
                    favorite.remote_id
                ),
            ));
        }
    }
    for file in files.iter().skip(1) {
        let path = file["path"].as_str().unwrap_or_default();
        actions.push(planned(
            "delete_file",
            None,
            None,
            file["id"].as_str().map(str::to_owned),
            Some(base_name(path)),
            format!("Delete redundant local file {}.", base_name(path)),
        ));
    }
    Ok(actions)
}

pub(super) fn counts(actions: &[Planned]) -> Value {
    let count = |kind: &str| actions.iter().filter(|a| a.kind == kind).count();
    json!({"added": count("add_favorite"), "removed": count("remove_favorite"), "reused": count("reuse_file"),
        "deleted": count("delete_file"), "needs_attention": count("attention")})
}

/// Plans `policy` over a full, uncapped duplicate scan and stores it as a preview run.
pub(super) async fn create_preview(
    db: &Database,
    policy: Policy,
    reason: &'static str,
) -> Result<Value> {
    let saved = policy.clone();
    let run = db
        .call(move |c| create_run(c, "preview", &saved, reason))
        .await?;
    let planned: Result<(usize, Vec<Planned>)> = async {
        let options = duplicates::Options {
            max_comparisons: u64::MAX,
            ..Default::default()
        };
        let result = duplicates::find(db, &options, |_| {}, &AtomicBool::new(false)).await?;
        let sites = boorus::sites(db).await?;
        let groups = result["groups"].as_array().cloned().unwrap_or_default();
        let total = groups.len();
        let actions = db
            .call(move |c| {
                let mut actions = Vec::new();
                for group in &groups {
                    actions.extend(plan_group(c, group, &policy, &sites)?);
                }
                Ok(actions)
            })
            .await?;
        Ok((total, actions))
    }
    .await;
    let id = run.clone();
    db.call(move |c| {
        match planned {
            Ok((total, actions)) => {
                let transaction = c.transaction()?;
                add_actions(&transaction, &id, &actions)?;
                let mut patch = counts(&actions);
                patch["status"] = json!("ready");
                patch["total_groups"] = json!(total);
                update_run(&transaction, &id, patch)?;
                transaction.commit()?;
            }
            Err(error) => update_run(
                c,
                &id,
                json!({"status": "failed", "error": error.to_string(), "completed_at": now()}),
            )?,
        }
        run_json(c, "id = ?2", &id)?
            .ok_or_else(|| Error::Storage("The duplicate preview was not saved.".into()))
    })
    .await
}

/// A match made from a thumbnail stacks the copies in the library, but is not sure enough to
/// delete a file or a favorite for: the group only gets a note.
fn matched_from_thumbnail(group: &str, files: &[&Value]) -> Option<Planned> {
    let remote = files.iter().find(|f| f["locationType"] == "REMOTE")?;
    let name = base_name(remote["path"].as_str().unwrap_or_default());
    Some(Planned {
        group: group.to_owned(),
        kind: "attention",
        provider: None,
        remote_id: None,
        file_id: remote["id"].as_str().map(str::to_owned),
        message: format!("{name} was matched from its thumbnail because its original is not on this device, so this group stays unchanged."),
        file_name: Some(name),
    })
}
