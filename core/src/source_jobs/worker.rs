//! The background worker: recovering interrupted runs, restoring sources and ticking the queue.

use super::*;

/// Fails the searches the last run left unfinished. The check holds up no screen: a cold
/// read of this table takes seconds, and there is usually nothing to recover.
pub(super) async fn recover_interrupted(db: &Database) -> Result<()> {
    let interrupted = db
        .background_read(|c| {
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
    restore_pauses(&db).await;
    if let Err(error) = recover_interrupted(&db).await {
        eprintln!("Cannot recover image searches: {error}");
    }
    let mut restore = Some((String::new(), String::new()));
    loop {
        restore_next(&db, &mut restore).await;
        let started = tokio::time::Instant::now();
        let searched = tick(&db, &Transport::default(), None).await;
        // A Fluffle search takes about a second; the gap keeps failing ones from repeating at once.
        let wait = if searched { SEARCH_GAP } else { IDLE_CHECK };
        tokio::time::sleep_until(started + wait).await;
    }
}

/// The shortest time between the starts of two rounds of searches.
const SEARCH_GAP: Duration = Duration::from_secs(1);
/// How often an empty queue is checked again for new files and ended pauses.
const IDLE_CHECK: Duration = Duration::from_secs(10);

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
    match next_restorable(db, created, id).await {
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

/// The first file after `created` and `id` with a saved Fluffle match that gave no tags.
pub(super) async fn next_restorable(
    db: &Database,
    created: String,
    id: String,
) -> Result<Option<(String, String)>> {
    db
        .background_read(move |c| {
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
        .await
}

/// Runs one automatic search with each provider that can search now, on the first file of its
/// queue ([`due_files`]). Returns whether any search ran.
pub(super) async fn tick(db: &Database, transport: &Transport, endpoint: Option<&str>) -> bool {
    let ready = ready(db).await;
    let mut searched = false;
    for (provider, wait) in usable_providers(db).await {
        if !wait.is_zero() {
            continue;
        }
        // Files searched again leave SauceNAO's last searches of the day to files added later.
        let new_only = provider == "SAUCENAO" && keeps_reserve(*db.sources.sauce_quota());
        let ready = ready.clone();
        let next = db
            .background_read(move |c| due_files(c, provider, &ready, new_only, 1))
            .await;
        let id = match next {
            Ok(ids) => match ids.into_iter().next() {
                Some(id) => id,
                None => continue,
            },
            Err(error) => {
                eprintln!("Cannot read image search queue: {error}");
                break;
            }
        };
        searched = true;
        if let Err(error) = run_with(db, &id, provider, transport, endpoint).await {
            let error = error.to_string();
            eprintln!("Automatic {provider} search: {error}");
            if let Some(wait) = limit_wait(&error) {
                pause(db, provider, wait).await;
            }
            continue;
        }
        // The answer just saved says what is left; a failed search says nothing about it.
        let quota = *db.sources.sauce_quota();
        if let Some(wait) = quota
            .filter(|_| provider == "SAUCENAO")
            .and_then(|(quota, _)| quota_wait(&quota))
        {
            pause(db, provider, wait).await;
        }
    }
    db.sources.busy.store(searched, Ordering::Relaxed);
    searched
}

/// Whether the last round of automatic searches found a file, so a background window should stay
/// open. A paused provider or an empty queue ends it.
pub(crate) fn waiting(db: &Database) -> bool {
    db.sources.busy.load(Ordering::Relaxed)
}
