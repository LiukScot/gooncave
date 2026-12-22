//! Backups moved by hand: a file in the sync format to download or import, and the database of an
//! old GoonCave server to take over. Both merge like a sync, so nothing on this device is deleted.

use crate::{
    boorus::access,
    db::{migrate_reference, Database, OWNER_ID},
    library::NOW,
    sync::{self, Device},
    Error, Result,
};
use axum::{
    extract::{multipart::MultipartError, DefaultBodyLimit, Multipart, State},
    http::header,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use tokio::io::AsyncWriteExt;

/// A backup file is compressed; this is far above any library's.
const MAX_BACKUP_BYTES: usize = 1 << 30;
/// Tables of the old server that belong to one account.
const ACCOUNT_TABLES: &[&str] = &[
    "folders",
    "user_settings",
    "user_booru_sites",
    "read_marks",
    "favorite_items",
    "favorite_choices",
];

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route(
            "/backup",
            get(download)
                .post(restore)
                .layer(DefaultBodyLimit::max(MAX_BACKUP_BYTES)),
        )
        // An old server's database can be several gigabytes; it is streamed to a file.
        .route(
            "/backup/old-database",
            post(take_over).layer(DefaultBodyLimit::disable()),
        )
}

fn bad_upload(error: MultipartError) -> Error {
    eprintln!("Backup upload failed: {error}");
    Error::Invalid("The file did not arrive completely. Choose it again.".into())
}

async fn download(State(db): State<Database>) -> Result<impl IntoResponse> {
    let body = db.call(|c| sync::backup_file(c)).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/gzip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"gooncave-backup.json.gz\"".to_owned(),
            ),
        ],
        body,
    ))
}

async fn restore(State(db): State<Database>, mut multipart: Multipart) -> Result<Json<Value>> {
    let mut bytes = None;
    while let Some(field) = multipart.next_field().await.map_err(bad_upload)? {
        if field.name() == Some("file") {
            bytes = Some(field.bytes().await.map_err(bad_upload)?);
        }
    }
    let bytes = bytes.ok_or_else(|| Error::Invalid("Choose a backup file to import.".into()))?;
    let _running = db.sync.running.lock().await;
    let worker = db.clone();
    let result = db
        .call(move |c| sync::import_backup(c, &worker.sync, &bytes))
        .await?;
    db.sync.wake.notify_one();
    Ok(Json(result))
}

async fn take_over(State(db): State<Database>, mut multipart: Multipart) -> Result<Json<Value>> {
    let copy = tempfile::NamedTempFile::new_in(&db.library().temp)?;
    let mut username = None;
    let mut received = false;
    {
        let mut out = tokio::fs::File::from_std(copy.reopen()?);
        while let Some(mut field) = multipart.next_field().await.map_err(bad_upload)? {
            match field.name() {
                Some("username") => username = Some(field.text().await.map_err(bad_upload)?),
                Some("file") => {
                    while let Some(chunk) = field.chunk().await.map_err(bad_upload)? {
                        out.write_all(&chunk).await?;
                    }
                    received = true;
                }
                _ => {}
            }
        }
        out.flush().await?;
    }
    let username = username
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::Invalid("Enter your user name on the old GoonCave.".into()))?;
    if !received {
        return Err(Error::Invalid(
            "Choose the database file of the old GoonCave.".into(),
        ));
    }
    let (records, credentials) =
        tokio::task::spawn_blocking(move || read_old(copy.path(), &username))
            .await
            .map_err(|error| Error::Storage(format!("old database reader stopped: {error}")))??;
    let _running = db.sync.running.lock().await;
    let worker = db.clone();
    let result = db
        .call(move |c| {
            let result = sync::take(c, &worker.sync, records)?;
            keep_credentials(c, &credentials)?;
            Ok(result)
        })
        .await?;
    db.sync.wake.notify_one();
    Ok(Json(result))
}

/// Site key, address, engine, user name, API key and session cookie.
type Credentials = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The shared records and site credentials of one account in an old server's database. Works on
/// a private copy, which it rewrites so the account looks like this device's owner.
fn read_old(path: &Path, username: &str) -> Result<(sync::Records, Vec<Credentials>)> {
    let not_gooncave = || {
        Error::Invalid(
            "This file is not a GoonCave database. On the old server it is storage/data.db, or the file named by DATA_FILE.".into(),
        )
    };
    let mut c = Connection::open(path)?;
    c.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'users'",
        [],
        |_| Ok(()),
    )
    .optional()
    .map_err(|_| not_gooncave())?
    .ok_or_else(not_gooncave)?;
    migrate_reference(&mut c).map_err(|error| {
        eprintln!("Cannot bring the old database up to date: {error}");
        Error::Invalid(
            "This database comes from a GoonCave version this app cannot read. Update the old server, then copy its database again.".into(),
        )
    })?;
    let account: String = c
        .query_row(
            "SELECT id FROM users WHERE lower(username) = lower(?1)",
            [username],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            Error::Invalid(format!(
                "The old database has no account named {username}. Check the user name you log in with."
            ))
        })?;
    // Foreign keys stay off: other accounts' rows are dropped without cascading through the copy.
    c.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let tx = c.transaction()?;
    for table in ACCOUNT_TABLES {
        tx.execute(
            &format!("DELETE FROM {table} WHERE user_id IS NOT ?1"),
            [&account],
        )?;
        tx.execute(&format!("UPDATE {table} SET user_id = ?1"), [OWNER_ID])?;
    }
    tx.commit()?;
    c.execute_batch("CREATE TEMP VIEW library_folders AS SELECT * FROM folders;")?;
    let records = sync::export(&c, &Device::load(&c)?)?;
    let mut statement = c.prepare(
        "SELECT coalesce(preset_key, 'url:' || base_url), base_url, engine, username, api_key, session_cookie
         FROM user_booru_sites
         WHERE username IS NOT NULL OR api_key IS NOT NULL OR session_cookie IS NOT NULL",
    )?;
    let credentials = statement
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((records, credentials))
}

/// Gives sites without credentials on this device the ones they had on the old server, only
/// where the site still has the same address and engine. Like a credentials change in Accounts,
/// it forgets what the site answered without them.
fn keep_credentials(c: &Connection, credentials: &[Credentials]) -> Result<()> {
    for (site, base, engine, username, api_key, cookie) in credentials {
        let filled = c
            .prepare(&format!(
                "UPDATE user_booru_sites SET username = ?4, api_key = ?5, session_cookie = ?6,
                   updated_at = {NOW}
                 WHERE user_id = ?7 AND coalesce(preset_key, 'url:' || base_url) = ?1
                   AND base_url = ?2 AND engine = ?3
                   AND username IS NULL AND api_key IS NULL AND session_cookie IS NULL
                 RETURNING id"
            ))?
            .query_map(
                params![site, base, engine, username, api_key, cookie, OWNER_ID],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in filled {
            access::forget(c, &id)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
