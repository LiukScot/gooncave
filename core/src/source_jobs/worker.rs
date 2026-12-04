//! The background worker: recovering interrupted runs, restoring sources and ticking the queue.

use super::*;

/// Fails the searches the last run left unfinished. The check holds up no other request: a cold
/// read of this table takes seconds, and there is usually nothing to recover.
pub(super) async fn recover_interrupted(db: &Database) -> Result<()> {
    let interrupted = db
        .read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM provider_runs WHERE status IN ('RUNNING','PENDING'))",
                [],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .await?;
    if !interrupted {
        return Ok(());
    }
    db.call(|c| {
        c.execute("UPDATE provider_runs SET status='FAILED',error='Image search was interrupted. Retry the search.',completed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE status IN ('RUNNING','PENDING')",[])?;
        Ok(())
    })
    .await
}

pub(crate) async fn watch(db: Database) {
    // A restart clears the pauses, also on the iPhone, where the database outlives the server.
    db.sources.paused().clear();
    if let Err(error) = recover_interrupted(&db).await {
        eprintln!("Cannot recover image searches: {error}");
    }
    let mut timer = tokio::time::interval(Duration::from_secs(10));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut restore = Some((String::new(), String::new()));
    loop {
        timer.tick().await;
        restore_next(&db, &mut restore).await;
        tick(&db, &Transport::default(), None).await;
    }
}

/// Copies tags from the next file's saved Fluffle matches that gave none yet: matches saved before
/// their picture was checked, or whose check could not download the preview. Each file is visited
/// once per app run; `cursor` is the last one visited, and `None` once all were.
/// It waits until the app is quiet, so it does not hold the database while the person uses the app.
pub(super) async fn restore_next(db: &Database, cursor: &mut Option<(String, String)>) {
    let Some((created, id)) = cursor.clone() else {
        return;
    };
    crate::favorite_links::wait_for_quiet().await;
    let Ok(_guard) = db.sources.writes.try_lock() else {
        return;
    };
    let next = db
        .read(move |c| {
            Ok(c.query_row("SELECT f.created_at,f.id FROM files f JOIN library_folders folders ON folders.id=f.folder_id
                WHERE folders.user_id=?1 AND f.location_type='LOCAL' AND (f.created_at,f.id)>(?2,?3)
                AND EXISTS(SELECT 1 FROM provider_runs r, json_each(r.results) m WHERE r.file_id=f.id AND r.provider='FLUFFLE'
                    AND r.status='COMPLETED' AND json_extract(m.value,'$.score')>=95
                    AND NOT EXISTS(SELECT 1 FROM file_tags ft WHERE ft.file_id=f.id AND ft.source_url=json_extract(m.value,'$.sourceUrl')))
                ORDER BY f.created_at,f.id LIMIT 1",
                rusqlite::params![OWNER_ID, created, id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .optional()?)
        })
        .await;
    match next {
        Ok(Some((created, id))) => {
            *cursor = Some((created, id.clone()));
            if let Err(error) = refresh_sources(db, &id, true).await {
                eprintln!("Cannot copy tags from saved Fluffle matches: {error}");
            }
        }
        Ok(None) => *cursor = None,
        Err(error) => eprintln!("Cannot read saved Fluffle matches: {error}"),
    }
}

/// Runs one automatic search: the oldest file for which a provider is [`due`].
pub(super) async fn tick(db: &Database, transport: &Transport, endpoint: Option<&str>) {
    let targets = db.call(|c| automatic_targets(c)).await;
    let targets = match targets {
        Ok(targets) => targets,
        Err(error) => {
            eprintln!("Cannot read source targets: {error}");
            return;
        }
    };
    if targets == json!([]) {
        return;
    }
    let providers = usable_providers(db)
        .await
        .into_iter()
        .filter(|(_, wait)| wait.is_zero())
        .map(|(provider, _)| provider)
        .collect::<Vec<_>>();
    if providers.is_empty() {
        return;
    }
    let next = db.read(move |c| {
        Ok(c.query_row(&format!("SELECT f.id,p.value FROM files f JOIN library_folders folders ON folders.id=f.folder_id JOIN json_each(?3) p
            WHERE folders.user_id=?1 AND f.location_type='LOCAL' AND NOT {FOUND} AND {} ORDER BY f.created_at,f.id,p.key LIMIT 1", due("p.value", "'now'")),
            rusqlite::params![OWNER_ID,targets.to_string(),json!(providers).to_string(),limits()],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?)
    }).await;
    match next {
        Ok(Some((id, provider))) => {
            if let Err(error) = run_with(db, &id, &provider, transport, endpoint).await {
                let error = error.to_string();
                eprintln!("Automatic {provider} search: {error}");
                if let Some(wait) = limit_wait(&error) {
                    eprintln!(
                        "Automatic {provider} searches paused for {} seconds.",
                        wait.as_secs()
                    );
                    db.sources
                        .paused()
                        .insert(provider, tokio::time::Instant::now() + wait);
                }
            }
        }
        Ok(None) => {}
        Err(error) => eprintln!("Cannot read image search queue: {error}"),
    }
}
