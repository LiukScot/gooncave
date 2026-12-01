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

pub(crate) async fn refresh_file(db: &Database, id: &str) -> Result<Option<usize>> {
    let _guard = db.sources.writes.try_lock().map_err(|_| {
        Error::Remote(
            "Another source update is running. Wait for it to finish, then try again.".into(),
        )
    })?;
    refresh_saved(db, id).await
}

/// The saved search results that are trusted and point at one of `sites`, with their score and
/// whether their picture must be checked first.
fn trusted_candidates(
    rows: &[Value],
    sites: &[boorus::Site],
) -> Result<Vec<(String, String, f64, bool)>> {
    let mut candidates = Vec::new();
    for row in rows.iter().filter(|r| r["status"] == "COMPLETED") {
        let provider = row["provider"]
            .as_str()
            .ok_or_else(|| Error::Storage("Invalid saved source provider.".into()))?;
        for value in row["results"]
            .as_array()
            .ok_or_else(|| Error::Storage("Invalid saved source results.".into()))?
        {
            let Some(url) = value["sourceUrl"].as_str() else {
                continue;
            };
            let score = value["score"].as_f64().unwrap_or(0.0);
            let matched = Match {
                url: url.into(),
                score,
                name: None,
                thumbnail: None,
                distance: value["distance"].as_f64(),
            };
            if !matched.trusted(provider) {
                continue;
            }
            if let Some(site) = sites
                .iter()
                .find(|s| source_store::candidate(s, url).is_some())
            {
                let source = site.public["presetKey"]
                    .as_str()
                    .unwrap_or(&site.id)
                    .to_owned();
                candidates.push((source, url.into(), score, provider == "FLUFFLE"));
            }
        }
    }
    Ok(candidates)
}

pub(crate) async fn refresh_saved(db: &Database, id: &str) -> Result<Option<usize>> {
    refresh_sources(db, id, false).await
}

/// [`refresh_saved`], or with `unchecked_only` just the matches whose picture was never checked.
async fn refresh_sources(db: &Database, id: &str, unchecked_only: bool) -> Result<Option<usize>> {
    let mut cancellation = db.sources.cancel.subscribe();
    let generation = *cancellation.borrow();
    let id = id.to_owned();
    let (file, known, rows) = db
        .call(move |c| {
            Ok((
                source_store::any_file(c, &id)?,
                source_store::known_sources(c, &id)?,
                source_store::runs(c, &id)?,
            ))
        })
        .await?;
    let Some(file) = file else { return Ok(None) };
    let sites = boorus::sites(db).await?;
    let mut candidates = trusted_candidates(&rows, &sites)?;
    // A post the file already has tags from was checked when they were copied, and one SauceNAO
    // also matched needs no check.
    let confirmed = known
        .iter()
        .map(|(_, url)| url.clone())
        .chain(candidates.iter().filter(|c| !c.3).map(|c| c.1.clone()))
        .collect::<Vec<_>>();
    for candidate in &mut candidates {
        candidate.3 &= !confirmed.contains(&candidate.1);
    }
    if unchecked_only {
        candidates.retain(|c| c.3);
    } else {
        candidates.extend(known.into_iter().map(|(site, url)| (site, url, 0.0, false)));
    }
    // A match to check against the picture waits until the picture is on this device.
    let unchecked = candidates.iter().filter(|c| c.3).count();
    if !file.local {
        candidates.retain(|c| !c.3);
    }
    let sources = select_sources(candidates);
    if sources.is_empty() {
        if !file.local && unchecked > 0 {
            return Err(Error::Invalid(
                "Its image search found a post to compare with the picture, which is on another device. Download it with Keep on device, then update the tags.".into(),
            ));
        }
        return Ok(Some(0));
    }
    tokio::select! {
        result=refresh(db,&file,&sources)=>Ok(Some(result?)),
        _=cancellation.wait_for(|current|*current!=generation)=>Err(Error::Remote("Tag refresh was cancelled. Completed updates were kept.".into())),
    }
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

/// How long automatic searches with a provider stop after it reports a request limit.
/// SauceNAO sends no reset time: its 30-second window is waited out, and any other
/// limit is checked again hourly, which costs one refused request an hour.
fn limit_wait(error: &str) -> Option<Duration> {
    match error {
        source_remote::SAUCE_SHORT_LIMIT => Some(Duration::from_secs(30)),
        source_remote::SAUCE_DAILY_LIMIT | source_remote::REQUEST_LIMIT => {
            Some(Duration::from_secs(60 * 60))
        }
        _ => None,
    }
}

/// Whether run `r` counts: one that only hit a request limit does not. `?4` is [`limits`].
const COUNTS: &str = "coalesce(r.error,'') NOT IN (SELECT value FROM json_each(?4))";

/// Whether file `f` already has tags from a target site. `?2` is [`automatic_targets`].
const FOUND: &str = "EXISTS(SELECT 1 FROM file_tags ft WHERE ft.file_id=f.id AND lower(ft.source) IN (SELECT lower(value) FROM json_each(?2)) AND ft.source_url IS NOT NULL)";

fn limits() -> String {
    json!([
        source_remote::REQUEST_LIMIT,
        source_remote::SAUCE_DAILY_LIMIT,
        source_remote::SAUCE_SHORT_LIMIT
    ])
    .to_string()
}

/// The SQL condition for an automatic search of file `f`, on this device and without a target,
/// with provider `provider` at the time `at`, both SQL expressions: it searches daily, for a week
/// from its first run. SauceNAO waits for a Fluffle run, so its quota goes to files Fluffle could
/// not match.
fn due(provider: &str, at: &str) -> String {
    // `NOT BETWEEN`, not an OR of two dates: the OR lets SQLite pick the (provider, created_at)
    // index and read every run of that provider for each file, seconds on a large library.
    format!(
        "NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.provider={provider} AND {COUNTS}
            AND r.created_at NOT BETWEEN strftime('%Y-%m-%dT%H:%M:%fZ',{at},'-7 days') AND strftime('%Y-%m-%dT%H:%M:%fZ',{at},'-1 day'))
        AND ({provider}<>'SAUCENAO' OR EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.provider='FLUFFLE' AND {COUNTS}))"
    )
}

/// The earliest time a provider is [`due`] for file `f`, as an SQL expression, `NULL` when none
/// has a search left. `?3` is [`ready`].
fn next_due() -> String {
    // Between runs only the passing of a day makes a provider due, so one time is enough to try.
    // The first condition is part of `due`: it skips a finished week after reading one run.
    // `LIMIT -1` makes SQLite work out each time once, and `+` keeps it off the index named in `due`.
    format!(
        "(SELECT min(next.at) FROM (SELECT p.key AS provider,max(p.value,coalesce(
            (SELECT strftime('%Y-%m-%dT%H:%M:%fZ',max(+r.created_at),'+1 day') FROM provider_runs r
                WHERE r.file_id=f.id AND r.provider=p.key AND {COUNTS}),p.value)) AS at FROM json_each(?3) p
            WHERE NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.provider=p.key AND {COUNTS}
                AND +r.created_at<strftime('%Y-%m-%dT%H:%M:%fZ','now','-7 days')) LIMIT -1) next WHERE {})",
        due("next.provider", "next.at")
    )
}

/// The providers automatic searches can use, each with how long its request limit still holds.
async fn usable_providers(db: &Database) -> Vec<(&'static str, Duration)> {
    let sauce_ready = match key(db).await {
        Ok(key) => key.is_some_and(|k| !k.is_empty()),
        Err(error) => {
            eprintln!("Cannot read SauceNAO settings: {error}");
            false
        }
    };
    let now = tokio::time::Instant::now();
    let mut paused = db.sources.paused();
    paused.retain(|_, until| *until > now);
    ["FLUFFLE", "SAUCENAO"]
        .into_iter()
        .filter(|p| *p != "SAUCENAO" || sauce_ready)
        .map(|p| {
            (
                p,
                paused.get(p).map_or(Duration::ZERO, |until| *until - now),
            )
        })
        .collect()
}

/// From when automatic searches can use each provider, for [`next_search`] and [`progress`].
pub(crate) async fn ready(db: &Database) -> String {
    let now = SystemTime::now();
    let from = usable_providers(db)
        .await
        .into_iter()
        .map(|(provider, wait)| (provider, iso_millis(now + wait)))
        .collect::<HashMap<_, _>>();
    json!(from).to_string()
}

/// What automatic search does next with a file: `{"state":"scheduled","at":…}`, or a `state` of
/// `running`, `off` (no target site), `found`, `away` (the original is on another device) or
/// `expired` (no provider has a search left). `at` is the earliest time; the search then waits
/// for those of older files. `Null` when the file is not in the library.
pub(crate) fn next_search(c: &rusqlite::Connection, id: &str, ready: &str) -> Result<Value> {
    let targets = automatic_targets(c)?;
    let row = c
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.status IN ('RUNNING','PENDING')),
                {FOUND},f.location_type='LOCAL',{}
                FROM files f JOIN library_folders folders ON folders.id=f.folder_id WHERE f.id=?5 AND folders.user_id=?1", next_due()),
            rusqlite::params![OWNER_ID, targets.to_string(), ready, limits(), id],
            |r| {
                Ok((
                    r.get::<_, bool>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    Ok(match row {
        None => Value::Null,
        Some((true, ..)) => json!({"state":"running"}),
        Some(_) if targets == json!([]) => json!({"state":"off"}),
        Some((_, true, ..)) => json!({"state":"found"}),
        Some((_, _, false, _)) => json!({"state":"away"}),
        Some((.., Some(at))) => json!({"state":"scheduled","at":at}),
        Some(_) => json!({"state":"expired"}),
    })
}

/// How many files on this device have a target, have no search left (`failed`) or can still be
/// searched (`pending`).
pub(crate) fn progress(c: &rusqlite::Connection, ready: &str) -> Result<Value> {
    let targets = automatic_targets(c)?.to_string();
    let (total, matched, failed) = c.query_row(
        &format!("SELECT count(*),coalesce(sum(found),0),coalesce(sum(NOT found AND {} IS NULL),0)
            FROM (SELECT f.id,{FOUND} AS found FROM files f JOIN library_folders folders ON folders.id=f.folder_id
                WHERE folders.user_id=?1 AND f.location_type='LOCAL' LIMIT -1) f", next_due()),
        rusqlite::params![OWNER_ID, targets, ready, limits()],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
    )?;
    Ok(json!({"total":total,"matched":matched,"pending":total-matched-failed,"failed":failed}))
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
mod tests {
    use super::*;
    use axum::{http::StatusCode, response::IntoResponse, routing::post, Json, Router};
    use std::{
        process::Command,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        },
    };

    #[tokio::test]
    async fn automatic_search_requires_an_enabled_selected_booru() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('active',?1,'Example','e621','https://example.test',1,'E621',1,0,'now','now'),
                ('disabled',?1,'Disabled','danbooru','https://disabled.test',1,'DANBOORU',0,1,'now','now')", [OWNER_ID])?;
            crate::db::write_setting(c,"source_targets", &json!(["WD14","MANUAL","unknown","DANBOORU"]))?;
            assert_eq!(automatic_targets(c)?, json!([]));
            crate::db::write_setting(c,"source_targets", &json!(["E621","active","DANBOORU"]))?;
            assert_eq!(automatic_targets(c)?, json!(["e621"]));
            c.execute("UPDATE user_booru_sites SET enabled=0 WHERE id='active'", [])?;
            assert_eq!(automatic_targets(c)?, json!([]));
            assert_eq!(read_setting(c,"source_targets", &json!([]))?, json!(["E621","active","DANBOORU"]));
            Ok(())
        }).await.unwrap();
    }

    #[tokio::test]
    async fn saved_fluffle_results_are_trusted_by_match_class_and_checked_first() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('e621',?1,'e621','e621','https://e621.net',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            Ok(())
        }).await.unwrap();
        let sites = boorus::sites(&db).await.unwrap();
        let rows = |distance: f64| {
            vec![json!({"status":"COMPLETED","provider":"FLUFFLE","results":[
                {"sourceUrl":"https://e621.net/posts/9","score":100.0,"distance":distance}
            ]})]
        };
        for distance in [0.97, 0.01] {
            assert_eq!(
                trusted_candidates(&rows(distance), &sites).unwrap(),
                vec![(
                    "E621".to_string(),
                    "https://e621.net/posts/9".to_string(),
                    100.0,
                    true
                )]
            );
        }
        let sauce = vec![
            json!({"status":"COMPLETED","provider":"SAUCENAO","results":[
                {"sourceUrl":"https://e621.net/posts/9","score":92.0}
            ]}),
        ];
        assert_eq!(
            trusted_candidates(&sauce, &sites).unwrap(),
            vec![(
                "E621".to_string(),
                "https://e621.net/posts/9".to_string(),
                92.0,
                false
            )]
        );
    }

    #[test]
    fn selects_the_most_confident_source_per_site() {
        assert_eq!(
            select_sources(vec![
                ("e621".into(), "https://e621.net/posts/1".into(), 0.0, false),
                (
                    "e621".into(),
                    "https://e621.net/posts/2".into(),
                    91.0,
                    false
                ),
                ("e621".into(), "https://e621.net/posts/3".into(), 98.0, true),
                (
                    "danbooru".into(),
                    "https://danbooru.donmai.us/posts/4".into(),
                    100.0,
                    false
                ),
            ]),
            vec![
                (
                    "danbooru".into(),
                    "https://danbooru.donmai.us/posts/4".into(),
                    false
                ),
                ("e621".into(), "https://e621.net/posts/3".into(), true),
            ]
        );
    }

    #[tokio::test]
    async fn video_search_uses_an_interior_frame_instead_of_the_title_screen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("clip.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x32:d=0.05",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x32:d=1.95",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let bytes = media::source_image(&path, MediaKind::Video, Some(2000))
            .await
            .unwrap();
        let preview = directory.path().join("preview.png");
        std::fs::write(&preview, bytes).unwrap();
        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(preview)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        assert!(decoded.status.success());
        let pixel = &decoded.stdout[..3];
        assert!(
            pixel[2] > 200 && pixel[0] < 20 && pixel[1] < 20,
            "{pixel:?}"
        );
    }

    #[tokio::test]
    async fn cancels_queued_searches_and_allows_a_fresh_request() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        let guard = db.sources.writes.lock().await;
        let mut queued = Vec::new();
        for _ in 0..MAX_QUEUED_SEARCHES {
            let db = db.clone();
            queued.push(tokio::spawn(
                async move { run(&db, "missing", "FLUFFLE").await },
            ));
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            while db.sources.queue.available_permits() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(run(&db, "missing", "FLUFFLE")
            .await
            .unwrap_err()
            .to_string()
            .contains("Another image search"));
        db.sources
            .cancel
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        for job in queued {
            let error = tokio::time::timeout(Duration::from_secs(1), job)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err();
            assert!(error.to_string().contains("cancelled"));
        }
        drop(guard);
        assert_eq!(db.sources.queue.available_permits(), MAX_QUEUED_SEARCHES);
        assert!(run(&db, "missing", "FLUFFLE").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn searches_a_scanned_file_and_keeps_good_matches_when_provider_fails() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        assert!(boorus::sites(&db).await.unwrap().is_empty());
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x32",
                "-frames:v",
                "1",
            ])
            .arg(db.library().root.join("sample.png"))
            .status()
            .unwrap();
        assert!(status.success());
        crate::library::scan(&db).await.unwrap();
        let id = db
            .call(|c| {
                Ok(c.query_row("SELECT id FROM files LIMIT 1", [], |r| {
                    r.get::<_, String>(0)
                })?)
            })
            .await
            .unwrap();
        let fail = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let (failed, count) = (fail.clone(), calls.clone());
        let app=Router::new().route("/search",post(move|| {
            let (fail,calls)=(failed.clone(),count.clone());
            async move {
                calls.fetch_add(1,Ordering::SeqCst);
                if fail.load(Ordering::SeqCst) {return StatusCode::TOO_MANY_REQUESTS.into_response();}
                Json(json!({"results":[{"url":"https://e621.net/posts/7","platform":"e621","match":"exact","distance":0.05}]})).into_response()
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/search", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let transport = Transport {
            allow_loopback: true,
        };
        let result = run_with(&db, &id, "FLUFFLE", &transport, Some(&endpoint))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result["status"], "COMPLETED");
        assert_eq!(result["sourceUrl"], "https://e621.net/posts/7");
        assert_eq!(result["score"].as_f64(), Some(100.0));
        fail.store(true, Ordering::SeqCst);
        let error = run_with(&db, &id, "FLUFFLE", &transport, Some(&endpoint))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("request limit"));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "uploads must not retry automatically"
        );
        let lookup = id.clone();
        let rows = db
            .call(move |c| source_store::runs(c, &lookup))
            .await
            .unwrap();
        assert_eq!(
            rows.iter().filter(|r| r["status"] == "COMPLETED").count(),
            1
        );
        assert_eq!(rows.iter().filter(|r| r["status"] == "FAILED").count(), 1);
        assert!(!rows.iter().any(|r| r["status"] == "RUNNING"));
        let lookup = id.clone();
        let listed = db
            .call(move |c| {
                let mut files = vec![json!({"id":lookup})];
                source_store::attach_runs(c, &mut files)?;
                Ok(files)
            })
            .await
            .unwrap();
        assert_eq!(listed[0]["providers"]["FLUFFLE"]["status"], "COMPLETED");
        assert_eq!(
            listed[0]["providers"]["FLUFFLE"]["sourceUrl"],
            "https://e621.net/posts/7"
        );
        server.abort();
        let _ = server.await;
        drop(db);
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        assert_eq!(
            db.call(move |c| Ok(source_store::runs(c, &id)?.len()))
                .await
                .unwrap(),
            2
        );
    }

    #[tokio::test]
    async fn sauce_limit_pauses_automatic_searches_without_skipping_files() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        for (name, color) in [("first.png", "blue"), ("second.png", "red")] {
            let status = Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("color=c={color}:s=64x32"))
                .args(["-frames:v", "1"])
                .arg(db.library().root.join(name))
                .status()
                .unwrap();
            assert!(status.success());
        }
        crate::library::scan(&db).await.unwrap();
        db.call(|c| {
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('active',?1,'Example','e621','https://example.test',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            c.execute("INSERT INTO provider_credentials (user_id,provider,username,api_key,updated_at) VALUES (?1,'SAUCENAO','user','fake-key','now')", [OWNER_ID])?;
            crate::db::write_setting(c, "source_targets", &json!(["E621"]))?;
            Ok(())
        })
        .await
        .unwrap();
        let limited = Arc::new(AtomicBool::new(true));
        let sauce_calls = Arc::new(AtomicUsize::new(0));
        let (limit, count) = (limited.clone(), sauce_calls.clone());
        let app = Router::new().route(
            "/search",
            post(move |mut form: axum::extract::Multipart| {
                let (limit, count) = (limit.clone(), count.clone());
                async move {
                    let mut sauce = false;
                    while let Some(field) = form.next_field().await.unwrap() {
                        sauce |= field.name() == Some("api_key");
                    }
                    if !sauce {
                        return Json(json!({"results":[]})).into_response();
                    }
                    count.fetch_add(1, Ordering::SeqCst);
                    if limit.load(Ordering::SeqCst) {
                        return (
                            StatusCode::TOO_MANY_REQUESTS,
                            Json(json!({"header":{"message":"Daily Search Limit Exceeded."}})),
                        )
                            .into_response();
                    }
                    Json(json!({"header":{"status":0},"results":[]})).into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/search", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let transport = Transport {
            allow_loopback: true,
        };
        let completed = |provider: &'static str| {
            db.call(move |c| {
                Ok(c.query_row(
                    "SELECT count(DISTINCT file_id) FROM provider_runs WHERE provider=?1 AND status='COMPLETED'",
                    [provider],
                    |r| r.get::<_, i64>(0),
                )?)
            })
        };
        let pause = |provider: &str, until| {
            db.sources.paused().insert(provider.to_owned(), until);
        };
        let now = tokio::time::Instant::now;
        pause("FLUFFLE", now() + Duration::from_secs(60));
        tick(&db, &transport, Some(&endpoint)).await;
        assert_eq!(
            sauce_calls.load(Ordering::SeqCst),
            0,
            "SauceNAO waits for Fluffle"
        );
        pause("FLUFFLE", now());
        for _ in 0..6 {
            tick(&db, &transport, Some(&endpoint)).await;
        }
        assert_eq!(completed("FLUFFLE").await.unwrap(), 2);
        assert_eq!(
            sauce_calls.load(Ordering::SeqCst),
            1,
            "searches must stop once SauceNAO reports its limit"
        );
        let until = db.sources.paused()["SAUCENAO"];
        assert!(until > now() + Duration::from_secs(30 * 60));
        limited.store(false, Ordering::SeqCst);
        pause("SAUCENAO", now());
        for _ in 0..6 {
            tick(&db, &transport, Some(&endpoint)).await;
        }
        assert_eq!(
            completed("SAUCENAO").await.unwrap(),
            2,
            "every file passed over during the limit gets its SauceNAO search"
        );
        assert_eq!(sauce_calls.load(Ordering::SeqCst), 3);
        server.abort();
        let _ = server.await;
    }

    #[tokio::test]
    async fn the_next_search_of_a_file_follows_the_scheduler() {
        const HOUR: i64 = 60;
        const DAY: i64 = 24 * HOUR;
        type Run = (&'static str, i64, Option<&'static str>);
        /// The saved runs with their age in minutes, whether SauceNAO has a key, the minutes
        /// Fluffle is paused for, and the minutes until the next search or the state without one.
        type Case = (
            &'static [Run],
            bool,
            u64,
            std::result::Result<i64, &'static str>,
        );
        const LIMITED: &[Run] = &[
            ("FLUFFLE", 2 * HOUR, None),
            ("SAUCENAO", HOUR, Some(source_remote::SAUCE_DAILY_LIMIT)),
        ];
        let cases: [Case; 11] = [
            (&[], true, 0, Ok(0)),
            (&[], true, 30, Ok(30)),
            (LIMITED, true, 0, Ok(0)),
            (LIMITED, false, 0, Ok(22 * HOUR)),
            (&[("FLUFFLE", HOUR, None)], false, 0, Ok(23 * HOUR)),
            (&[("FLUFFLE", HOUR, None)], true, 0, Ok(0)),
            (&[("FLUFFLE", 25 * HOUR, None)], false, 30, Ok(30)),
            (&[("FLUFFLE", 8 * DAY, None)], false, 0, Err("expired")),
            (
                &[("FLUFFLE", 8 * DAY, Some(source_remote::REQUEST_LIMIT))],
                false,
                0,
                Ok(0),
            ),
            (
                &[
                    ("FLUFFLE", 6 * DAY + 12 * HOUR, None),
                    ("FLUFFLE", HOUR, None),
                ],
                false,
                0,
                Err("expired"),
            ),
            (
                &[("FLUFFLE", 8 * DAY, None), ("SAUCENAO", HOUR, None)],
                true,
                0,
                Ok(23 * HOUR),
            ),
        ];
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        db.call(|c| {
            c.execute("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE','now','now')", [OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')", [])?;
            c.execute("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/file.png',1,'now','hash','IMAGE','now','now')", [])?;
            c.execute("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at)
                VALUES ('active',?1,'Example','e621','https://example.test',1,'E621',1,0,'now','now')", [OWNER_ID])?;
            Ok(())
        }).await.unwrap();
        let change = |sql: &'static str| db.call(move |c| Ok(c.execute(sql, [])?));
        let shown = async |id: &'static str| {
            let ready = ready(&db).await;
            db.call(move |c| Ok((next_search(c, id, &ready)?, progress(c, &ready)?)))
                .await
                .unwrap()
        };
        assert_eq!(shown("file").await.0, json!({"state":"off"}));
        db.call(|c| crate::db::write_setting(c, "source_targets", &json!(["E621"])))
            .await
            .unwrap();
        for (number, (runs, keyed, pause, expected)) in cases.into_iter().enumerate() {
            db.call(move |c| {
                c.execute("DELETE FROM provider_runs", [])?;
                c.execute("DELETE FROM provider_credentials", [])?;
                if keyed {
                    c.execute("INSERT INTO provider_credentials (user_id,provider,api_key,updated_at) VALUES (?1,'SAUCENAO','fake-key','now')", [OWNER_ID])?;
                }
                for (index, (provider, age, error)) in runs.iter().enumerate() {
                    c.execute("INSERT INTO provider_runs (id,file_id,provider,status,cached_hit,error,created_at)
                        VALUES (?1,'file',?2,'COMPLETED',0,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now',?4))",
                        rusqlite::params![index.to_string(), provider, error, format!("-{age} minutes")])?;
                }
                Ok(())
            }).await.unwrap();
            db.sources.paused().insert(
                "FLUFFLE".into(),
                tokio::time::Instant::now() + Duration::from_secs(pause * 60),
            );
            let (next, counts) = shown("file").await;
            let failed = i64::from(expected.is_err());
            assert_eq!(
                counts,
                json!({"total":1,"matched":0,"pending":1-failed,"failed":failed}),
                "case {number}"
            );
            match expected {
                Err(state) => assert_eq!(next["state"], state, "case {number}"),
                Ok(minutes) => {
                    assert_eq!(next["state"], "scheduled", "case {number}");
                    let at = next["at"].as_str().unwrap().to_owned();
                    let seconds: f64 = db
                        .call(move |c| {
                            Ok(c.query_row(
                                "SELECT (julianday(?1)-julianday('now'))*86400",
                                [at],
                                |r| r.get(0),
                            )?)
                        })
                        .await
                        .unwrap();
                    assert!(
                        (seconds - (minutes * 60) as f64).abs() < 30.0,
                        "case {number}: {next}"
                    );
                }
            }
            // The scheduler searches the file now only when the window says it is due. The file
            // does not exist on disk, so a search it starts saves a failed run and asks no site.
            let count = || {
                db.call(|c| {
                    Ok(c.query_row("SELECT count(*) FROM provider_runs", [], |r| {
                        r.get::<_, i64>(0)
                    })?)
                })
            };
            let before = count().await.unwrap();
            tick(&db, &Transport::default(), None).await;
            assert_eq!(
                count().await.unwrap() > before,
                expected == Ok(0),
                "case {number}"
            );
        }
        let found = json!({"total":1,"matched":1,"pending":0,"failed":0});
        change("INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,source_url,created_at,updated_at)
            VALUES ('file','tag','tag','general','E621','https://example.test/posts/1','now','now')").await.unwrap();
        assert_eq!(shown("file").await, (json!({"state":"found"}), found));
        change("UPDATE user_booru_sites SET enabled=0")
            .await
            .unwrap();
        let (next, counts) = shown("file").await;
        assert_eq!(next, json!({"state":"off"}));
        assert_eq!(counts["matched"], 0, "a disabled site is not a target");
        change("UPDATE user_booru_sites SET enabled=1")
            .await
            .unwrap();
        change("DELETE FROM file_tags").await.unwrap();
        change("UPDATE files SET location_type='REMOTE'")
            .await
            .unwrap();
        let (next, counts) = shown("file").await;
        assert_eq!(next, json!({"state":"away"}));
        assert_eq!(counts["total"], 0);
        change("UPDATE provider_runs SET status='RUNNING'")
            .await
            .unwrap();
        assert_eq!(shown("file").await.0, json!({"state":"running"}));
        assert_eq!(shown("missing").await.0, Value::Null);
    }

    /// The (provider, created_at) index makes SQLite read every run of a provider for each file:
    /// seconds on a large library.
    #[tokio::test]
    async fn the_next_search_reads_only_the_runs_of_its_file() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        let sql = format!(
            "EXPLAIN QUERY PLAN SELECT {},(SELECT p.key FROM json_each(?3) p WHERE {}) FROM files f",
            next_due(),
            due("p.key", "'now'")
        );
        let searches = db
            .call(move |c| {
                let mut plan = c.prepare(&sql)?;
                let steps = plan
                    .query_map(rusqlite::params![1, 2, "{}", "[]"], |r| {
                        r.get::<_, String>("detail")
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(steps
                    .into_iter()
                    .filter(|step| step.contains("idx_provider_runs"))
                    .collect::<Vec<_>>())
            })
            .await
            .unwrap();
        assert!(!searches.is_empty());
        assert!(
            searches.iter().all(|step| step.contains("file_id=?")),
            "{searches:?}"
        );
    }

    #[tokio::test]
    async fn a_restarted_server_clears_the_pauses() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(
            &directory.path().join("data"),
            &directory.path().join("library"),
        )
        .unwrap();
        db.sources.paused().insert(
            "FLUFFLE".into(),
            tokio::time::Instant::now() + Duration::from_secs(3600),
        );
        let watching = tokio::spawn(watch(db.clone()));
        tokio::time::timeout(Duration::from_secs(10), async {
            while !db.sources.paused().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the restart kept the pause");
        watching.abort();
        let _ = watching.await;
    }
}
