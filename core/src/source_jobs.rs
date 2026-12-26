use crate::{
    booru_http::Transport,
    boorus,
    db::{read_setting, write_setting, Database, OWNER_ID},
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
    sync::{
        atomic::{AtomicBool, Ordering},
        MutexGuard, PoisonError,
    },
    time::{Duration, SystemTime},
};
use tokio::sync::{watch, Mutex, Semaphore};

mod refresh;
mod schedule;
pub(crate) use {refresh::*, schedule::*};

mod runs;
mod worker;
pub(crate) use {runs::*, worker::*};

const MAX_QUEUED_SEARCHES: usize = 4;

pub(crate) fn search_settings(c: &rusqlite::Connection) -> Result<(bool, Value)> {
    let mut targets = read_setting(c, "source_targets", &json!([]))?;
    if let Some(items) = targets.as_array_mut().filter(|items| !items.is_empty()) {
        let mut sites =
            c.prepare("SELECT id,preset_key,base_url FROM user_booru_sites WHERE user_id=?1")?;
        let mut rows = sites.query([OWNER_ID])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let key: Option<String> = row.get(1)?;
            let address = format!("url:{}", row.get::<_, String>(2)?);
            for item in &mut *items {
                if item
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&id) || s == address)
                {
                    *item = json!(key.as_ref().unwrap_or(&id));
                }
            }
        }
    }
    let legacy = targets.as_array().is_some_and(|sites| !sites.is_empty());
    let enabled = read_setting(c, "source_automatic", &json!(legacy))?
        .as_bool()
        .ok_or_else(|| {
            Error::Storage("Invalid automatic search setting. Check File sources.".into())
        })?;
    Ok((enabled, targets))
}

fn automatic_targets(c: &rusqlite::Connection) -> Result<(bool, Value)> {
    let (enabled, targets) = search_settings(c)?;
    let selected = targets
        .as_array()
        .filter(|items| items.len() <= 64 && items.iter().all(|item| item.as_str().is_some()))
        .ok_or_else(|| {
            Error::Storage("Invalid saved source targets. Update File sources settings.".into())
        })?;
    let mut query = c.prepare("SELECT DISTINCT lower(coalesce(preset_key,id)) FROM user_booru_sites
        WHERE user_id=?1 AND enabled=1 AND (json_array_length(?2)=0 OR EXISTS(SELECT 1 FROM json_each(?2)
        WHERE lower(value)=lower(user_booru_sites.id) OR lower(value)=lower(user_booru_sites.preset_key)))
        ORDER BY 1 LIMIT ?3")?;
    let sources = query
        .query_map(
            rusqlite::params![
                OWNER_ID,
                json!(selected).to_string(),
                boorus::MAX_SITES as i64
            ],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((enabled, json!(sources)))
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
    /// What SauceNAO's last answer said is left, by any search, manual ones included, and when.
    sauce_quota: std::sync::Mutex<Option<(source_remote::Quota, tokio::time::Instant)>>,
    /// Whether the last round of automatic searches found a file to search.
    busy: AtomicBool,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            writes: Mutex::new(()),
            queue: Semaphore::new(MAX_QUEUED_SEARCHES),
            cancel: watch::channel(0).0,
            paused: Default::default(),
            sauce_quota: Default::default(),
            busy: AtomicBool::new(false),
        }
    }
}

impl Job {
    fn paused(&self) -> MutexGuard<'_, HashMap<String, tokio::time::Instant>> {
        self.paused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sauce_quota(&self) -> MutexGuard<'_, Option<(source_remote::Quota, tokio::time::Instant)>> {
        self.sauce_quota
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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

#[cfg(test)]
mod tests;
