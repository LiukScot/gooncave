use crate::{db::Database, library::NOW, tags, Error, Result};
use flate2::read::GzDecoder;
use reqwest::{Client, Url};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io::Read,
    path::Path,
    time::Duration,
};
use tokio::io::AsyncWriteExt;

mod fetch;
mod staging;
use {fetch::*, staging::*};

/// Where the vocabulary comes from: e621's database export and Danbooru's API.
struct Sources<'a> {
    export: &'a str,
    danbooru: &'a str,
}

const PUBLIC: Sources = Sources {
    export: "https://static1.e621.net/data/db_export",
    danbooru: "https://danbooru.donmai.us",
};
const WEEK: i64 = 7 * 24 * 60 * 60;
const PAGE_SIZE: usize = 1000;
const NAME_BUDGET: usize = 4000;
const MAX_EXPORT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const RETRIES: &[u64] = &[2, 10, 30];
const VERSION: &str = "2";
const MAX_RELATION_ROWS: usize = 1_000_000;
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// Wait before the next attempt after this many failures in a row: soon after a short outage, then
/// longer, so a download that keeps failing fetches the exports at most once a day.
const RETRY_DELAYS_SECONDS: [i64; 5] = [5 * 60, 15 * 60, 60 * 60, 6 * 60 * 60, 24 * 60 * 60];

/// Seconds to wait after the last attempt; with no failure yet, the shortest wait still keeps
/// an attempt that died with the process from starting again at once.
fn retry_delay(failures: i64) -> i64 {
    let step = usize::try_from(failures.saturating_sub(1)).unwrap_or(0);
    RETRY_DELAYS_SECONDS[step.min(RETRY_DELAYS_SECONDS.len() - 1)]
}

fn failures(c: &Connection) -> Result<i64> {
    Ok(meta(c, "failures")?
        .and_then(|value| value.parse().ok())
        .unwrap_or(0))
}

type Graph = BTreeMap<String, BTreeSet<String>>;

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::Storage(format!("tag database import: {error}"))
}

fn meta(c: &Connection, key: &str) -> Result<Option<String>> {
    Ok(
        c.query_row("SELECT value FROM tag_db_meta WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .optional()?,
    )
}
fn set_meta(c: &Connection, key: &str, value: &str) -> Result<()> {
    c.execute("INSERT INTO tag_db_meta (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;
    Ok(())
}

/// Marks the import failed and returns how many attempts in a row have failed.
fn record_failure(c: &mut Connection) -> Result<i64> {
    let tx = c.transaction()?;
    let failures = failures(&tx)? + 1;
    set_meta(&tx, "state", "failed")?;
    set_meta(&tx, "failures", &failures.to_string())?;
    tx.commit()?;
    Ok(failures)
}

fn needs_refresh(c: &Connection) -> Result<bool> {
    let requested = meta(c, "state")?.as_deref() == Some("queued");
    let has_tags:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM file_tags ft JOIN files f ON f.id=ft.file_id JOIN library_folders fo ON fo.id=f.folder_id)",[],|r|r.get(0))?;
    let stale:bool=c.query_row("SELECT COALESCE((SELECT value<>?1 FROM tag_db_meta WHERE key='import_version'),1)
                OR COALESCE((SELECT unixepoch(value)<=unixepoch()-?2 OR unixepoch(value) IS NULL FROM tag_db_meta WHERE key='imported_at'),1)",params![VERSION,WEEK],|r|r.get(0))?;
    let retry = attempted_before(c, retry_delay(failures(c)?))?;
    Ok(requested || (has_tags && stale && retry))
}

/// Whether the last download attempt started at least `seconds` ago, or never happened.
fn attempted_before(c: &Connection, seconds: i64) -> Result<bool> {
    Ok(c.query_row(
        "SELECT COALESCE((SELECT unixepoch(value)<=unixepoch()-?1 FROM tag_db_meta WHERE key='attempted_at'),1)",
        [seconds],
        |r| r.get(0),
    )?)
}

/// Queues again an import that a closed process interrupted, and a failed one at least 5 minutes
/// old: the network has often changed since.
fn resume(c: &Connection) -> Result<()> {
    let state = meta(c, "state")?;
    if state.as_deref() == Some("running")
        || (state.as_deref() == Some("failed") && attempted_before(c, RETRY_DELAYS_SECONDS[0])?)
    {
        set_meta(c, "state", "queued")?;
    }
    Ok(())
}

pub(crate) async fn watch(db: Database) {
    // The first tick is delayed so opening the library never waits for remote vocabulary.
    let mut timer =
        tokio::time::interval_at(tokio::time::Instant::now() + POLL_INTERVAL, POLL_INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // A process interruption leaves no half-import, but must permit the next attempt.
    if let Err(e) = db.call(|c| resume(c)).await {
        eprintln!("Cannot resume tag database import: {e}");
    }
    loop {
        timer.tick().await;
        let due = db.call(|c| needs_refresh(c)).await;
        match due {
            Ok(true) => {
                if let Err(e) = refresh(&db, &PUBLIC).await {
                    match db.call(record_failure).await {
                        Ok(failures) => eprintln!(
                            "[developer] Tag vocabulary download failed {failures} times in a row; previous vocabulary kept, next try in {} minutes: {e}",
                            retry_delay(failures) / 60
                        ),
                        Err(save) => eprintln!("[developer] Tag vocabulary download failed: {e}; the failure could not be saved: {save}"),
                    }
                }
            }
            Ok(false) => {}
            Err(e) => eprintln!("Cannot check tag database refresh: {e}"),
        }
    }
}

async fn refresh(db: &Database, sources: &Sources<'_>) -> Result<()> {
    db.call(|c| {let tx=c.transaction()?;set_meta(&tx,"state","running")?;
        tx.execute(&format!("INSERT INTO tag_db_meta (key,value) VALUES ('attempted_at',{NOW}) ON CONFLICT(key) DO UPDATE SET value=excluded.value"),[])?;tx.commit()?;Ok(())}).await?;
    let client = Client::builder()
        .user_agent("GoonCave/0.0 (https://github.com/LiukScot/gooncave)")
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(invalid)?;
    let directory = std::sync::Arc::new(tempfile::tempdir_in(&db.library().temp)?);
    for name in ["tag_aliases", "tag_implications", "tags"] {
        download(&client, sources.export, name, directory.path()).await?;
    }
    let aliases = relations(&client, sources.danbooru, "tag_aliases").await?;
    let implications = relations(&client, sources.danbooru, "tag_implications").await?;
    let stage_directory = directory.clone();
    tokio::task::spawn_blocking(move || stage(stage_directory.path(), aliases, implications))
        .await
        .map_err(invalid)??;
    let names=db.call(|c| {let mut s=c.prepare("SELECT DISTINCT ft.tag FROM file_tags ft JOIN files f ON f.id=ft.file_id JOIN library_folders fo ON fo.id=f.folder_id WHERE ft.source<>'MANUAL' AND ft.category='general' ORDER BY ft.tag")?;
        let names=s.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(names)}).await?;
    let staging = directory.path().join("vocabulary.sqlite");
    let path = staging.clone();
    let missing_directory = directory.clone();
    let missing = tokio::task::spawn_blocking(move || -> Result<Vec<String>> {
        let _directory = missing_directory;
        let c = Connection::open(path)?;
        let mut missing = Vec::new();
        for name in names {
            let exists: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM tag_categories WHERE tag=?1)",
                [&name],
                |r| r.get(0),
            )?;
            if !exists {
                missing.push(name);
            }
        }
        Ok(missing)
    })
    .await
    .map_err(invalid)??;
    let categories = categories(&client, sources.danbooru, missing).await?;
    let path = staging.clone();
    let category_directory = directory.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let _directory = category_directory;
        let mut c = Connection::open(path)?;
        let tx = c.transaction()?;
        for (tag, category) in categories {
            tx.execute(
                "INSERT OR IGNORE INTO tag_categories VALUES (?1,?2)",
                params![tag, category],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
    .await
    .map_err(invalid)??;
    // Keep the temporary directory alive until the blocking transaction has finished, even on cancellation.
    let imported_from = format!("{} {}", sources.export, sources.danbooru);
    db.call(move |c| {
        let _directory = directory;
        apply(c, &staging, &imported_from)
    })
    .await
}

#[cfg(test)]
mod tests;
