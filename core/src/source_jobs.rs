use crate::{
    booru_http::Transport,
    boorus,
    db::{read_setting, Database, OWNER_ID},
    gallery_matches,
    library::iso_millis,
    media::{self, MediaKind},
    source_matches::Match,
    source_remote,
    source_store::{self, File},
    Error, Result,
};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};
use tokio::sync::{watch, Mutex, Semaphore};

mod refresh;
mod schedule;
pub(crate) use {refresh::*, schedule::*};

const MAX_QUEUED_SEARCHES: usize = 4;

fn automatic_targets(c: &rusqlite::Connection) -> Result<Value> {
    let targets = read_setting(c, "source_targets", &json!([]))?;
    let selected = targets
        .as_array()
        .filter(|items| items.len() <= 64 && items.iter().all(|item| item.as_str().is_some()))
        .ok_or_else(|| {
            Error::Storage("Invalid saved source targets. Update File sources settings.".into())
        })?;
    let mut query = c.prepare("SELECT DISTINCT lower(coalesce(preset_key,id)) FROM user_booru_sites
        WHERE user_id=?1 AND enabled=1 AND EXISTS(SELECT 1 FROM json_each(?2)
        WHERE lower(value)=lower(user_booru_sites.id) OR lower(value)=lower(user_booru_sites.preset_key))
        ORDER BY 1 LIMIT 32")?;
    let sources = query
        .query_map(
            rusqlite::params![OWNER_ID, json!(selected).to_string()],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!(sources))
}

/// A source a file's tags can come from: site, post address, and whether the post must first be
/// checked to show the same picture.
type Source = (String, String, bool);

fn select_sources(mut candidates: Vec<(String, String, f64, bool)>) -> Vec<Source> {
    candidates.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut sources: Vec<Source> = Vec::new();
    for (source, url, _, check) in candidates {
        if !sources.iter().any(|(key, ..)| key == &source) {
            sources.push((source, url, check));
        }
    }
    sources
}

pub(crate) struct Job {
    pub writes: Mutex<()>,
    queue: Semaphore,
    pub cancel: watch::Sender<u64>,
    /// Until when automatic searches with each provider wait, after it reported a request limit.
    paused: std::sync::Mutex<HashMap<String, tokio::time::Instant>>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            writes: Mutex::new(()),
            queue: Semaphore::new(MAX_QUEUED_SEARCHES),
            cancel: watch::channel(0).0,
            paused: Default::default(),
        }
    }
}

impl Job {
    fn paused(&self) -> MutexGuard<'_, HashMap<String, tokio::time::Instant>> {
        self.paused.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) async fn key(db: &Database) -> Result<Option<String>> {
    db.call(|c| {
        Ok(c.query_row(
            "SELECT api_key FROM provider_credentials WHERE user_id=?1 AND provider='SAUCENAO'",
            [OWNER_ID],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
    })
    .await
}

pub(crate) async fn refresh(db: &Database, file: &File, matches: &[Source]) -> Result<usize> {
    let sites = boorus::sites(db).await?;
    let mut updated = 0;
    let mut failure = None;
    for (source, url, check) in matches {
        let Some(site) = sites
            .iter()
            .find(|s| s.id == *source || s.public["presetKey"].as_str() == Some(source))
        else {
            continue;
        };
        let Some(id) = source_store::candidate(site, url) else {
            continue;
        };
        match crate::explore::tagged_post(&Transport::default(), site, &id).await {
            Ok(Some(post)) => {
                if *check {
                    let path = db.library().resolve_file(
                        std::path::Path::new(&file.folder),
                        std::path::Path::new(&file.path),
                    )?;
                    let size = file.width.zip(file.height);
                    match gallery_matches::post_contradicts_file(
                        &Transport::default(),
                        site,
                        &post,
                        &path,
                        &file.kind,
                        size,
                    )
                    .await
                    {
                        Ok(false) => {}
                        Ok(true) => {
                            eprintln!("[developer] A Fluffle match on {} shows another picture, so it was removed from a file.", site.id);
                            let (id, url) = (file.id.clone(), url.clone());
                            db.call(move |c| source_store::remove_match(c, &id, &url))
                                .await?;
                            continue;
                        }
                        Err(error) => {
                            failure = Some(error);
                            continue;
                        }
                    }
                }
                let snapshot = file.clone();
                let site = site.clone();
                let url = url.clone();
                updated += usize::from(
                    db.call(move |c| source_store::apply_tags(c, &snapshot, &site, &url, &post))
                        .await?,
                );
            }
            Ok(None) => {
                failure = Some(Error::Remote(
                    "A source post is no longer available. Existing tags were kept.".into(),
                ));
            }
            Err(error) => {
                failure = Some(error);
            }
        }
    }
    if let Some(error) = failure {
        return Err(Error::Remote(format!(
            "Some source tags could not update. Completed updates were kept. {error}"
        )));
    }
    Ok(updated)
}

pub(crate) async fn run(db: &Database, id: &str, provider: &str) -> Result<Option<Value>> {
    run_with(db, id, provider, &Transport::default(), None).await
}

async fn run_with(
    db: &Database,
    id: &str,
    provider: &str,
    transport: &Transport,
    endpoint: Option<&str>,
) -> Result<Option<Value>> {
    if !["SAUCENAO", "FLUFFLE"].contains(&provider) {
        return Err(Error::Invalid("Choose SauceNAO or Fluffle.".into()));
    }
    let _queued = db.sources.queue.try_acquire().map_err(|_| {
        Error::Remote(
            "Another image search is running. Wait for it to finish, then try again.".into(),
        )
    })?;
    let mut cancellation = db.sources.cancel.subscribe();
    let generation = *cancellation.borrow();
    let guard = tokio::select! {
        guard=db.sources.writes.lock()=>guard,
        _=cancellation.wait_for(|current|*current!=generation)=>return Err(Error::Remote("Image search was cancelled. You can retry it.".into())),
    };
    let lookup = id.to_owned();
    let Some(file) = db.call(move |c| source_store::file(c, &lookup)).await? else {
        return Ok(None);
    };
    let credential = key(db).await?;
    if provider == "SAUCENAO" && credential.as_deref().is_none_or(str::is_empty) {
        return Err(Error::Unavailable(
            "Add your SauceNAO API key in Settings → File sources before searching.",
        ));
    }
    let snapshot = file.clone();
    let name = provider.to_owned();
    let run = db
        .call(move |c| source_store::begin(c, &snapshot.id, &name))
        .await?;
    let work = async {
        let path = db.library().resolve_file(
            std::path::Path::new(&file.folder),
            std::path::Path::new(&file.path),
        )?;
        let kind = match file.kind.as_str() {
            "IMAGE" => MediaKind::Image,
            "VIDEO" => MediaKind::Video,
            _ => return Err(Error::Invalid("This media type cannot be searched.".into())),
        };
        let before = tokio::fs::metadata(&path).await?;
        if i64::try_from(before.len()).ok() != Some(file.size)
            || crate::library::iso_millis(before.modified()?) != file.mtime
        {
            return Err(Error::Remote(
                "This file changed. Wait for the library scan, then retry image search.".into(),
            ));
        }
        let image = media::source_image(&path, kind, file.duration_ms).await?;
        let after = tokio::fs::metadata(&path).await?;
        if after.len() != before.len() || after.modified()? != before.modified()? {
            return Err(Error::Remote(
                "This file changed while preparing image search. Refresh the library and retry."
                    .into(),
            ));
        }
        match endpoint {
            Some(endpoint) => {
                source_remote::upload(
                    transport,
                    transport.media_url(endpoint)?,
                    provider,
                    credential.as_deref(),
                    image,
                )
                .await
            }
            None => source_remote::search(transport, provider, credential.as_deref(), image).await,
        }
    };
    let answer = tokio::select! {
        answer=work=>answer,
        _=cancellation.wait_for(|current|*current!=generation)=>Err(Error::Remote("Image search was cancelled. You can retry it.".into())),
    };
    let (matches, error) = match answer {
        Ok(matches) => (matches, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    let error = if provider == "SAUCENAO" && key(db).await? != credential {
        Some("The image search account changed. Retry with the current account.".into())
    } else {
        error
    };
    let snapshot = file.clone();
    let saved = run.clone();
    let results = matches.clone();
    let message = error.clone();
    let persisted = db
        .call(move |c| {
            source_store::finish(c, &snapshot, &saved, &results, message.as_deref(), false)
        })
        .await?;
    if !persisted {
        return Err(Error::Remote(
            "This file changed during image search. Refresh the library and try again.".into(),
        ));
    }
    if let Some(message) = error {
        return Err(Error::Remote(message));
    }
    crate::duplicate_policy::notify(db, "provider-post-changed").await;
    let refreshed = refresh_saved(db, id).await;
    // Auto-favorite waits on favorites sync downloads, so it must not hold up other searches.
    drop(guard);
    // The match is saved even when its tags failed to load; a failed auto-favorite never fails the search.
    if let Err(error) = crate::auto_favorite::from_source(db, transport, &file).await {
        eprintln!("Auto-favorite for file {id} failed: {error}");
    }
    refreshed.map_err(|error| {
        Error::Remote(format!(
            "A source was found, but its tags could not update. Retry tag refresh. {error}"
        ))
    })?;
    let id = id.to_owned();
    db.call(move |c| {
        Ok(source_store::runs(c, &id)?
            .into_iter()
            .find(|r| r["id"] == run))
    })
    .await
}

/// Fails the searches the last run left unfinished. The check holds up no other request: a cold
/// read of this table takes seconds, and there is usually nothing to recover.
async fn recover_interrupted(db: &Database) -> Result<()> {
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
async fn restore_next(db: &Database, cursor: &mut Option<(String, String)>) {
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
async fn tick(db: &Database, transport: &Transport, endpoint: Option<&str>) {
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

#[cfg(test)]
mod tests;
