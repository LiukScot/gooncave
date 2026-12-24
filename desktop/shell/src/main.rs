//! The desktop app's core process. The Electron window starts it and talks to it over
//! stdin and stdout, one JSON object per line:
//!
//! - out `{"ready": origin, "scripts": {…}}` once the core serves the app at `origin`;
//! - out `{"id": n, "fetch": {…}}`, `{"id": n, "file": {…}}` and `{"id": n, "signIn": {…}}` for the hidden browser,
//!   answered in with `{"id": n, "ok": …}` or `{"id": n, "error": "unreachable" | "closed"}`;
//! - out `{"failed": {"title", "detail"}}` before exiting when the core cannot run;
//! - out `{"restart": true}` once an update is installed: the window closes and opens again in it;
//! - in `{"log": "line"}` prints a line of the window process and adds it to the app log, unless
//!   logs are off;
//! - in `{"close": true}`, or the end of stdin, uploads the last sync changes and exits.
//!
//! Anything else the core prints goes to stderr.
use gooncave_core::{
    browser::{
        cookie_domain, cookie_pairs, media_origin, origin, site, Browser, FilePage, Page, Pending,
        CHALLENGED, FETCH, FETCH_FILE, STOPPED, UNREACHABLE, USERNAME,
    },
    db::Database,
    eprintln,
    http::{AssetLoader, Frontend, Server},
};
use include_dir::{include_dir, Dir};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::AsyncBufReadExt,
    sync::{mpsc, oneshot},
};

const APP_ID: &str = "app.gooncave.desktop";
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
const BLOCKING_WORK_TIMEOUT: Duration = Duration::from_secs(2);
mod update;
mod window;
use window::*;

static FRONTEND: Dir = include_dir!("$CARGO_MANIFEST_DIR/../../frontend/dist");

fn frontend_asset(path: &str) -> Option<(Vec<u8>, String)> {
    let path = if path == "/" || path == "/app" || path.starts_with("/app/") {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let file = FRONTEND.get_file(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    Some((file.contents().to_vec(), mime.to_string()))
}

/// Writes one message line to the window.
fn send(message: &Value) {
    let mut out = std::io::stdout().lock();
    if let Err(error) = writeln!(out, "{message}").and_then(|()| out.flush()) {
        eprintln!("Cannot reach the GoonCave window: {error}");
    }
}

fn fail(title: &str, detail: &str) {
    send(&json!({"failed": {"title": title, "detail": detail}}));
}

/// `$XDG_DATA_HOME/app.gooncave.desktop`, where earlier versions kept the library too.
fn data_directory() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    Some(base.join(APP_ID))
}

/// Reads the window's lines from `input`: replies go to `remote`, and the first close request
/// or the end of the input closes `remote` and is sent on `close`.
async fn read_window(
    input: impl tokio::io::AsyncBufRead + Unpin,
    remote: Arc<Remote>,
    close: mpsc::Sender<()>,
) {
    let mut lines = input.lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => match serde_json::from_str::<Value>(&line) {
                Ok(message) if message.get("close").is_some() => break,
                Ok(message) if message.get("log").is_some() => {
                    eprintln!(
                        "{}",
                        message["log"].as_str().unwrap_or("unreadable log line")
                    );
                }
                Ok(message) => remote.answer(message),
                Err(error) => eprintln!("The GoonCave window sent an unreadable line: {error}"),
            },
            Ok(None) => break,
            Err(error) => {
                eprintln!("Cannot read from the GoonCave window: {error}");
                break;
            }
        }
    }
    remote.close();
    let _ = close.send(()).await;
}

async fn run(pictures: Option<PathBuf>) -> Result<(), ()> {
    let Some(directory) = data_directory() else {
        fail(
            "Library unavailable",
            "GoonCave could not find your home folder. Open GoonCave again from your desktop.",
        );
        return Err(());
    };
    // The library lives in the app's own data folder. Earlier versions kept it in Pictures,
    // which the Flatpak manifest still grants (xdg-pictures/gooncave) so it can be moved here.
    let library = directory.join("library");
    let database = match pictures {
        Some(pictures) => Database::open_moving(&directory, &library, &pictures.join("gooncave")),
        None => Database::open(&directory, &library),
    };
    let database = match database {
        Ok(database) => database,
        Err(error) => {
            eprintln!("Unable to open local library: {error}");
            fail("Library unavailable", "GoonCave could not open your library. Close other copies of GoonCave, check free disk space and permissions for the app's data folder, then open GoonCave again. Your saved data has not been deleted.");
            return Err(());
        }
    };
    let assets: AssetLoader = Arc::new(frontend_asset);
    let server = match Server::bind(database.clone(), 0, Frontend::Embedded(assets)).await {
        Ok(server) => server,
        Err(error) => {
            eprintln!("Unable to start the local core: {error}");
            fail("Library unavailable", &format!("GoonCave could not start its library ({error}). Open GoonCave again. Your saved data has not been deleted."));
            return Err(());
        }
    };
    let remote = Arc::new(Remote::default());
    gooncave_core::browser::register(Box::new(Window(remote.clone())));
    // Only a Flatpak has this file, and only a Flatpak can ask the portal for its update.
    if std::path::Path::new("/.flatpak-info").exists() {
        gooncave_core::app_update::register(Box::new(update::Portal));
    }
    send(&json!({
        "ready": server.origin,
        "scripts": {"fetch": FETCH, "file": FETCH_FILE, "challenged": CHALLENGED, "username": USERNAME},
    }));
    let (shutdown, stopped) = oneshot::channel();
    let mut task = tokio::spawn(server.serve(stopped));
    let (close, mut closing) = mpsc::channel(1);
    tokio::spawn(read_window(
        tokio::io::BufReader::new(tokio::io::stdin()),
        remote,
        close,
    ));
    tokio::select! {
        result = &mut task => {
            let error = match result {
                Ok(Ok(())) => "the local server ended".to_owned(),
                Ok(Err(error)) => error.to_string(),
                Err(error) => error.to_string(),
            };
            eprintln!("Local core stopped: {error}");
            fail("GoonCave stopped", &format!("The local library stopped working ({error}). Open GoonCave again. Your saved data has not been deleted."));
            return Err(());
        }
        _ = closing.recv() => {}
    }
    database.upload_before_close().await;
    let _ = shutdown.send(());
    match tokio::time::timeout(SHUTDOWN_TIMEOUT, task).await {
        Ok(Ok(Ok(()))) => Ok(()),
        result => {
            eprintln!("Local core did not finish shutdown cleanly: {result:?}");
            Err(())
        }
    }
}

/// The Pictures folder from `--pictures <folder>`, where earlier versions kept the library;
/// None without it, and an error for any other argument.
fn pictures_argument(mut arguments: impl Iterator<Item = String>) -> Result<Option<PathBuf>, ()> {
    let mut pictures = None;
    while let Some(argument) = arguments.next() {
        match (argument.as_str(), arguments.next()) {
            ("--pictures", Some(folder)) => pictures = Some(PathBuf::from(folder)),
            _ => return Err(()),
        }
    }
    Ok(pictures)
}

fn main() -> std::process::ExitCode {
    gooncave_core::limit_memory_arenas();
    let Ok(pictures) = pictures_argument(std::env::args().skip(1)) else {
        eprintln!("Usage: gooncave-desktop [--pictures <folder>]. The GoonCave window starts it.");
        return std::process::ExitCode::FAILURE;
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Cannot start the core runtime: {error}");
            fail("Library unavailable", "GoonCave could not start its library. Open GoonCave again. Your saved data has not been deleted.");
            return std::process::ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(run(pictures));
    // A disconnected request can leave its SQLite blocking task running. Work cut off
    // after this wait loses nothing: SQLite rolls back an unfinished transaction.
    runtime.shutdown_timeout(BLOCKING_WORK_TIMEOUT);
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(()) => std::process::ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests;
