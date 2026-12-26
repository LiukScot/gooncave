use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

pub const OWNER_ID: &str = "device-owner";

/// Searches read (`read`) and to read (`total`) by the running Subscriptions feed sync, and the
/// names of its sites; a `total` of 0 is a feed page reading older posts. `measured` names the
/// sites whose searches could be compared with their usual time, `slow` those over twice as long.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SyncProgress {
    pub(crate) read: usize,
    pub(crate) total: usize,
    pub(crate) sites: Vec<String>,
    pub(crate) measured: Vec<String>,
    pub(crate) slow: Vec<String>,
}

#[derive(Clone)]
pub struct Database {
    connection: Arc<Mutex<Connection>>,
    /// For the slow reads of sync and of other background jobs: after a start they read most of
    /// the database from the disk, and must not hold a connection a screen waits on.
    background_connection: Arc<Mutex<Connection>>,
    /// For screens' reads that count across the whole library, for the same reason.
    read_connection: Arc<Mutex<Connection>>,
    paths: Arc<LibraryPaths>,
    pub(crate) favorites: Arc<crate::favorites::Job>,
    pub(crate) subscriptions: Arc<tokio::sync::Mutex<()>>,
    /// A FurAffinity watchlist sync is waiting to start after a follow or an unfollow.
    pub(crate) watchlist_sync_queued: Arc<std::sync::atomic::AtomicBool>,
    /// Held by the saved Subscriptions feed sync.
    pub(crate) subscription_feed: Arc<tokio::sync::Mutex<()>>,
    pub(crate) subscription_progress: Arc<Mutex<Option<SyncProgress>>>,
    pub(crate) sources: Arc<crate::source_jobs::Job>,
    pub(crate) wd14: Arc<crate::wd14::Job>,
    pub(crate) duplicates: Arc<crate::duplicates::Job>,
    pub(crate) site_tags: Arc<crate::site_tags::Job>,
    pub(crate) sync: Arc<crate::sync::Job>,
    pub(crate) originals: Arc<crate::originals::Job>,
    pub(crate) scan: Arc<crate::library::Progress>,
    /// Changes whenever a row the gallery shows is written, by any job or screen. Starts from the
    /// clock, so a restarted core never repeats a value a screen saw before.
    pub(crate) library_version: Arc<AtomicU64>,
}

/// Tables whose rows decide which files the gallery lists, in what order, and what a card shows.
const GALLERY_TABLES: &[&str] = &[
    "files",
    "file_tags",
    "file_votes",
    "favorite_items",
    "file_post_relations",
    "trash",
    "folders",
    "active_library_folders",
];

/// Where media lives: `root` is the single library folder; `thumbnails` is regenerable cache.
pub struct LibraryPaths {
    pub root: PathBuf,
    pub thumbnails: PathBuf,
    pub(crate) models: PathBuf,
    /// For large temporary files: the system's temp folder can be RAM. Emptied at every start, so
    /// what a crash leaves behind does not stay.
    pub(crate) temp: PathBuf,
    /// What the core keeps of what it loaded from the sites (`crate::cache`).
    pub(crate) cache: PathBuf,
}

impl LibraryPaths {
    pub(crate) fn resolve_folder(&self, folder: &Path) -> Result<PathBuf> {
        let resolved = folder.canonicalize()?;
        if resolved != folder || !resolved.starts_with(&self.root) {
            return Err(Error::Invalid("This folder is outside the active library. Open the folder settings to choose an active folder.".into()));
        }
        Ok(resolved)
    }

    pub(crate) fn resolve_file(&self, folder: &Path, path: &Path) -> Result<PathBuf> {
        let folder = self.resolve_folder(folder)?;
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            folder.join(path)
        };
        let requested_parent = path
            .parent()
            .ok_or_else(|| Error::Invalid("Invalid library file path.".into()))?;
        let parent = requested_parent.canonicalize()?;
        if parent != requested_parent
            || !parent.starts_with(&folder)
            || !parent.starts_with(&self.root)
        {
            return Err(Error::Invalid(
                "This file is outside the active library and cannot be opened or deleted.".into(),
            ));
        }
        let path = parent.join(
            path.file_name()
                .ok_or_else(|| Error::Invalid("Invalid library file name.".into()))?,
        );
        if path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(Error::Invalid("This file was replaced by a symbolic link. Refresh the library before opening or deleting it.".into()));
        }
        match path.canonicalize() {
            Ok(resolved) if resolved.starts_with(&folder) && resolved.starts_with(&self.root) => {
                Ok(resolved)
            }
            Ok(_) => Err(Error::Invalid(
                "This file is outside the active library and cannot be opened or deleted.".into(),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
            Err(error) => Err(error.into()),
        }
    }
}

/// How long one job may hold a connection the screens wait on before the log names it.
const LONG_HOLD: Duration = Duration::from_secs(1);

/// Logs which code, `F`, kept the screens waiting for the database.
fn log_long_hold<F>(held: Duration) {
    if held >= LONG_HOLD {
        eprintln!(
            "[developer] Screens waited {:.1} s for the database, used by {}.",
            held.as_secs_f32(),
            std::any::type_name::<F>().replace("::{{closure}}", "")
        );
    }
}

impl Database {
    /// Uploads the changes the sync folder has not received yet, for at most 15 seconds.
    /// The server calls it on shutdown, and a shell when the last window closes.
    pub async fn upload_before_close(&self) {
        if tokio::time::timeout(crate::sync::CLOSE_TIMEOUT, crate::sync::flush(self))
            .await
            .is_err()
        {
            eprintln!("The last sync upload did not finish before closing.");
        }
    }
    /// Opens `library.sqlite` in `data_directory` and creates `library_root` when missing.
    pub fn open(data_directory: &Path, library_root: &Path) -> Result<Self> {
        Self::open_with_cache(data_directory, library_root, &data_directory.join("cache"))
    }
    /// Like `open`, with what the core keeps of the sites in `cache_directory`: a folder the
    /// system may empty and leaves out of backups, such as iOS's `Library/Caches`. It must be on
    /// the same volume as `data_directory`, because entries are moved there from its temp folder.
    pub fn open_with_cache(
        data_directory: &Path,
        library_root: &Path,
        cache_directory: &Path,
    ) -> Result<Self> {
        std::fs::create_dir_all(data_directory)?;
        crate::app_log::start(data_directory);
        std::fs::create_dir_all(library_root)?;
        let root = library_root.canonicalize()?;
        let thumbnails = data_directory.join("thumbnails");
        let temp = data_directory.join("temp");
        match std::fs::remove_dir_all(&temp) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("Cannot empty {}: {error}", temp.display());
            }
            _ => {}
        }
        std::fs::create_dir_all(&temp)?;
        let cache = cache_directory.to_path_buf();
        std::fs::create_dir_all(&cache)?;
        let database_path = data_directory.join("library.sqlite");
        let mut connection = connect(&database_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&database_path, std::fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in ["library.sqlite-wal", "library.sqlite-shm"] {
                match std::fs::set_permissions(
                    data_directory.join(name),
                    std::fs::Permissions::from_mode(0o600),
                ) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        migrate(&mut connection, MIGRATIONS)?;
        crate::library_move::follow_container(&mut connection, &root, &thumbnails)?;
        let sync = Arc::new(crate::sync::Job::default());
        let hook = sync.clone();
        let library_version = Arc::new(AtomicU64::new(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        ));
        let version = library_version.clone();
        connection.update_hook(Some(move |_, _: &str, table: &str, _| {
            hook.written(table);
            if GALLERY_TABLES.contains(&table) {
                version.fetch_add(1, Ordering::Relaxed);
            }
        }))?;
        crate::sync::track_files(&connection, sync.clone())?;
        // Keep the reference schema's foreign keys without exposing accounts or sessions.
        connection.execute(
            "INSERT INTO users (id, username, password_hash, library_root, created_at, updated_at)
             VALUES (?1, ?1, 'disabled', ?2, strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ','now'))
             ON CONFLICT(id) DO UPDATE SET library_root = excluded.library_root",
            params![OWNER_ID, root.to_string_lossy()],
        )?;
        connection.execute_batch(ACTIVE_FOLDERS)?;
        let background_connection = connect(&database_path)?;
        background_connection.execute_batch(ACTIVE_FOLDERS)?;
        let read_connection = connect(&database_path)?;
        read_connection.execute_batch(ACTIVE_FOLDERS)?;
        {
            let mut statement =
                connection.prepare("SELECT id, path FROM folders WHERE user_id = ?1")?;
            let rows = statement.query_map([OWNER_ID], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    PathBuf::from(row.get::<_, String>(1)?),
                ))
            })?;
            for row in rows {
                let (id, path) = row?;
                if path == root || path.parent() == Some(root.as_path()) {
                    connection
                        .execute("INSERT INTO active_library_folders (id) VALUES (?1)", [id])?;
                }
            }
        }
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            background_connection: Arc::new(Mutex::new(background_connection)),
            read_connection: Arc::new(Mutex::new(read_connection)),
            paths: Arc::new(LibraryPaths {
                root,
                thumbnails,
                models: data_directory.join("models"),
                temp,
                cache,
            }),
            favorites: Arc::new(crate::favorites::Job::default()),
            subscriptions: Arc::new(tokio::sync::Mutex::new(())),
            watchlist_sync_queued: Arc::default(),
            subscription_feed: Arc::new(tokio::sync::Mutex::new(())),
            subscription_progress: Arc::default(),
            sources: Arc::new(crate::source_jobs::Job::default()),
            wd14: Arc::new(crate::wd14::Job::default()),
            duplicates: Arc::new(crate::duplicates::Job::default()),
            site_tags: Arc::new(crate::site_tags::Job::default()),
            sync,
            originals: Arc::default(),
            scan: Arc::default(),
            library_version,
        })
    }

    pub fn library(&self) -> &LibraryPaths {
        &self.paths
    }

    pub async fn call<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || db.call_blocking(operation))
            .await
            .map_err(|error| Error::Storage(error.to_string()))?
    }

    /// For work already on a blocking thread. Never wait for a reader while holding this lock.
    pub(crate) fn call_blocking<T, F>(&self, operation: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T>,
    {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| Error::Storage("database lock poisoned".into()))?;
        let started = Instant::now();
        let result = operation(&mut connection);
        drop(connection);
        log_long_hold::<F>(started.elapsed());
        result
    }

    /// Like [`Self::call`] for a slow read of a background job, so no screen queues behind it.
    /// See [`Self::read_on`].
    pub(crate) async fn background_read<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        self.read_on(self.background_connection.clone(), operation)
            .await
    }

    /// Like [`Self::call`] for a slow read of a screen, so other screens do not queue behind it.
    /// See [`Self::read_on`].
    pub(crate) async fn read<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        self.read_on(self.read_connection.clone(), |c| {
            let started = Instant::now();
            let result = operation(c);
            log_long_hold::<F>(started.elapsed());
            result
        })
        .await
    }

    /// Runs `job` with the background connection busy, and fails when the job does not wait for
    /// it: its slow read would then hold a connection the screens wait on.
    #[cfg(test)]
    pub(crate) async fn assert_reads_in_background<T>(
        &self,
        job: impl std::future::Future<Output = T>,
    ) -> T {
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let (started, running) = tokio::sync::oneshot::channel();
        let db = self.clone();
        let busy = tokio::spawn(async move {
            db.background_read(move |_| {
                started.send(()).unwrap();
                finished.recv().ok();
                Ok(())
            })
            .await
        });
        running.await.unwrap();
        let mut job = std::pin::pin!(job);
        // The window watches for an end that must not come; on an empty library a job that does
        // not wait ends within milliseconds.
        let early = tokio::time::timeout(Duration::from_millis(500), &mut job).await;
        finish.send(()).unwrap();
        busy.await.unwrap().unwrap();
        assert!(
            early.is_err(),
            "the job read on a connection of the screens"
        );
        job.await
    }

    /// Runs `operation` on `database`, which sees the same active folders as the main connection,
    /// inside one read transaction so every query sees the same moment. `operation` may write
    /// only this connection's temp tables: a write to the library would make the main
    /// connection's read-then-write transactions fail with `SQLITE_BUSY`, which its busy timeout
    /// does not retry.
    async fn read_on<T, F>(&self, database: Arc<Mutex<Connection>>, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        let active: Vec<String> = self
            .call(|c| {
                let mut s = c.prepare("SELECT id FROM active_library_folders")?;
                let ids = s
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(ids)
            })
            .await?;
        tokio::task::spawn_blocking(move || {
            let mut connection = database
                .lock()
                .map_err(|_| Error::Storage("database lock poisoned".into()))?;
            // The temporary table lives in this connection's own temp database, not the library.
            let tx = connection.transaction()?;
            tx.execute("DELETE FROM active_library_folders", [])?;
            for id in active {
                tx.execute("INSERT INTO active_library_folders (id) VALUES (?1)", [id])?;
            }
            tx.commit()?;
            let read = connection.transaction()?;
            let result = operation(&read)?;
            read.commit()?;
            Ok(result)
        })
        .await
        .map_err(|error| Error::Storage(error.to_string()))?
    }

    pub async fn profile(&self) -> Result<Value> {
        self.call(|connection| {
            let statistics = read_setting(connection, crate::sync::ACTIVITY_CONSENT, &Value::Null)?.as_bool();
            Ok(connection.query_row(
                "SELECT id, username, library_root, created_at, updated_at FROM users WHERE id = ?1",
                [OWNER_ID],
                |row| Ok(json!({
                    "id": row.get::<_, String>(0)?, "username": row.get::<_, String>(1)?,
                    "libraryRoot": row.get::<_, String>(2)?, "createdAt": row.get::<_, String>(3)?,
                    "updatedAt": row.get::<_, String>(4)?, "lastLoginAt": null, "statistics": statistics,
                    "capabilities": {"library": true, "boorus": true, "favorites": true, "favoritesAutoSync": true, "subscriptions": true, "sourceMatching":true, "tagging":crate::wd14_model::available(), "duplicates": true, "autoFavorite": true, "tagRefresh": true, "sync": true, "browserSignIn": crate::browser::get().is_some(), "photoLibrary": crate::photos::get().is_some(), "shareSheet": crate::native_share::get().is_some(), "openFolder": !cfg!(target_os = "ios") && crate::browser::get().is_some()}
                })),
            )?)
        }).await
    }
}

const ACTIVE_FOLDERS: &str = "CREATE TEMP TABLE active_library_folders (id TEXT PRIMARY KEY);
    CREATE TEMP VIEW library_folders AS SELECT folders.* FROM folders JOIN active_library_folders USING (id);";

fn connect(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(30))?;
    connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
    Ok(connection)
}

fn migrate(connection: &mut Connection, migrations: &[(&str, &str)]) -> Result<()> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS __drizzle_migrations (
            id INTEGER PRIMARY KEY AUTOINCREMENT, hash TEXT NOT NULL UNIQUE,
            name TEXT, created_at INTEGER NOT NULL
        );",
    )?;
    for (name, sql) in migrations {
        let checksum: String = Sha256::digest(sql.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let previous: Option<String> = transaction
            .query_row(
                "SELECT hash FROM __drizzle_migrations WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        // The second preview bundled the trigger from 0053 in 0052. Accept only
        // that exact pair of revisions and retain the original installation record.
        const ORIGINAL: &str = "7356fa99569b7a982c8d049d824e98354e9662bc2dd14bc095c43f55bab53c67";
        const WITH_TRIGGER: &str =
            "61680c45c42ca2f13f5a6f8aef7f7c0c7d408bb7e0c4925c55ff604b775ef36c";
        match previous {
            Some(previous)
                if *name == "0052_source_retries.sql"
                    && checksum == ORIGINAL
                    && previous == WITH_TRIGGER =>
            {
                continue
            }
            Some(previous) if previous != checksum => {
                return Err(Error::Storage(format!(
                    "migration checksum mismatch: {name}"
                )))
            }
            Some(_) => continue,
            None => {}
        }
        transaction.execute_batch(sql)?;
        transaction.execute(
            "INSERT INTO __drizzle_migrations (hash, name, created_at) VALUES (?1, ?2, unixepoch() * 1000)",
            params![checksum, name],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

pub(crate) fn read_setting(connection: &Connection, key: &str, default: &Value) -> Result<Value> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT value FROM user_settings WHERE user_id = ?1 AND key = ?2",
            params![OWNER_ID, key],
            |row| row.get(0),
        )
        .optional()?;
    match raw {
        Some(raw) => serde_json::from_str(&raw)
            .map_err(|error| Error::Storage(format!("invalid setting {key}: {error}"))),
        None => Ok(default.clone()),
    }
}

pub(crate) fn write_setting(connection: &Connection, key: &str, value: &Value) -> Result<()> {
    connection.execute(
        "INSERT INTO user_settings (user_id, key, value) VALUES (?1, ?2, ?3)
         ON CONFLICT(user_id, key) DO UPDATE SET value = excluded.value",
        params![OWNER_ID, key, value.to_string()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
