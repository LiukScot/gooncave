use std::{path::PathBuf, sync::Arc};

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use tokio::{
    net::{TcpListener, TcpSocket},
    sync::oneshot,
};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

use crate::{
    db::{Database, OWNER_ID},
    settings, Error, Result,
};

mod content;
pub(crate) use content::*;

const LOCAL_HTTP_BACKLOG: u32 = 1024;

pub type AssetLoader = Arc<dyn Fn(&str) -> Option<(Vec<u8>, String)> + Send + Sync>;

pub enum Frontend {
    Embedded(AssetLoader),
    Directory(PathBuf),
}

pub struct Server {
    pub origin: String,
    pub router: Router,
    pub listener: TcpListener,
    database: Database,
}

/// Listens on the port saved by the last run, or a free one it then saves, so the app keeps
/// one origin and its site data across runs.
fn saved_port_listener(connection: &mut rusqlite::Connection) -> Result<TcpListener> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let saved: Option<String> = transaction
        .query_row(
            "SELECT value FROM meta WHERE key = 'core.http_port'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let port = match saved {
        Some(value) => value
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| Error::Storage("Invalid saved local HTTP port.".into()))?,
        None => 0,
    };
    let socket = TcpSocket::new_v4()?;
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind((std::net::Ipv4Addr::LOCALHOST, port).into()).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            Error::Storage("GoonCave's saved local port is in use. Close another running copy of GoonCave or the application using that port, then open GoonCave again.".into())
        } else { Error::Io(error) }
    })?;
    let listener = socket.listen(LOCAL_HTTP_BACKLOG)?;
    transaction.execute(
        "INSERT INTO meta (key, value) VALUES ('core.http_port', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [listener.local_addr()?.port().to_string()],
    )?;
    transaction.commit()?;
    Ok(listener)
}

/// The app's own pages and assets for a GET or HEAD outside the API; the app's routes are its
/// index page.
async fn serve_frontend(frontend: Arc<Frontend>, request: Request) -> Response {
    let path = request.uri().path();
    if !is_frontend_path(path)
        || !matches!(
            *request.method(),
            axum::http::Method::GET | axum::http::Method::HEAD
        )
    {
        return unavailable().await.into_response();
    }
    match frontend.as_ref() {
        Frontend::Embedded(assets) => match assets(path) {
            Some((bytes, mime)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        Frontend::Directory(directory) => {
            if path == "/" || path == "/app" || path.starts_with("/app/") {
                ServeFile::new(directory.join("index.html"))
                    .oneshot(request)
                    .await
                    .unwrap_or_else(|never| match never {})
                    .into_response()
            } else {
                ServeDir::new(directory)
                    .oneshot(request)
                    .await
                    .unwrap_or_else(|never| match never {})
                    .into_response()
            }
        }
    }
}

impl Server {
    pub async fn bind(database: Database, port: u16, frontend: Frontend) -> Result<Self> {
        let listener = if port == 0 {
            database.call(saved_port_listener).await?
        } else {
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?
        };
        let authority = listener.local_addr()?.to_string();
        let origin = format!("http://{authority}");
        let frontend = Arc::new(frontend);
        let frontend = any(move |request: Request| serve_frontend(frontend.clone(), request));
        let router = routes(database.clone())
            .fallback(frontend)
            .layer(middleware::from_fn(
                |request: Request, next: Next| async move {
                    crate::favorite_links::note_request(request.uri().path());
                    next.run(request).await
                },
            ))
            .layer(middleware::from_fn(move |request, next| {
                local_request(request, next, authority.clone())
            }));
        Ok(Self {
            origin,
            router,
            listener,
            database,
        })
    }

    /// Serves requests, scans the library and refreshes tag vocabulary until `shutdown` fires.
    pub async fn serve(self, shutdown: oneshot::Receiver<()>) -> std::io::Result<()> {
        let database = self.database.clone();
        let adopting = tokio::spawn(async move {
            if let Err(error) =
                crate::boorus::adopt_foreign_site_keys_in_background(&database).await
            {
                eprintln!("Cannot adopt the site keys of another device: {error}");
            }
        });
        let trimming = {
            let database = self.database.clone();
            tokio::spawn(async move {
                let trimmed = match crate::cache::sweep(&database).await {
                    Ok(()) => crate::cache::evict(&database).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = trimmed {
                    eprintln!("[developer] Cannot fit the cache to its limit: {error}");
                }
            })
        };
        let importer = tokio::spawn(crate::tag_import::watch(self.database.clone()));
        let favorites = tokio::spawn(crate::favorites::watch(self.database.clone()));
        let subscriptions = tokio::spawn(crate::subscription_feed::watch(self.database.clone()));
        let sources = tokio::spawn(crate::source_jobs::watch(self.database.clone()));
        let tagging = tokio::spawn(crate::wd14::watch(self.database.clone()));
        let duplicates = tokio::spawn(crate::duplicate_policy::watch(self.database.clone()));
        let syncing = tokio::spawn(crate::sync::watch(self.database.clone()));
        let originals = tokio::spawn(crate::originals::watch(self.database.clone()));
        let repair = tokio::spawn(crate::favorite_links::watch(self.database.clone()));
        let upgrades = tokio::spawn(crate::best_quality::watch(self.database.clone()));
        let closing = self.database.clone();
        let scanner = tokio::spawn(crate::library::watch(self.database));
        let _workers = Workers(
            [
                &adopting,
                &trimming,
                &importer,
                &favorites,
                &subscriptions,
                &sources,
                &tagging,
                &duplicates,
                &syncing,
                &originals,
                &repair,
                &upgrades,
                &scanner,
            ]
            .map(|worker| worker.abort_handle())
            .into(),
        );
        let result = axum::serve(self.listener, self.router)
            .with_graceful_shutdown(async {
                let _ = shutdown.await;
            })
            .await;
        // Each database write is its own transaction, so stopping between them loses nothing.
        adopting.abort();
        scanner.abort();
        repair.abort();
        importer.abort();
        favorites.abort();
        subscriptions.abort();
        sources.abort();
        let _ = sources.await;
        tagging.abort();
        let _ = tagging.await;
        // A policy run stopped between actions is marked interrupted and resumed on the next start.
        duplicates.abort();
        let _ = duplicates.await;
        originals.abort();
        let _ = originals.await;
        syncing.abort();
        let _ = syncing.await;
        closing.upload_before_close().await;
        let _ = favorites.await;
        let _ = importer.await;
        result
    }
}

/// Stops the workers when `serve` is dropped before its shutdown, as when the iPhone app drops a
/// server whose socket iOS took back: a dropped `JoinHandle` leaves its task running, and the next
/// server would start a second set beside it.
struct Workers(Vec<tokio::task::AbortHandle>);

impl Drop for Workers {
    fn drop(&mut self) {
        self.0.iter().for_each(tokio::task::AbortHandle::abort);
    }
}

fn is_frontend_path(path: &str) -> bool {
    path == "/"
        || path == "/app"
        || path.starts_with("/app/")
        || path.starts_with("/assets/")
        || path.starts_with("/site-logos/")
        || path == "/favicon.ico"
        || path == "/favicon.png"
        || path == "/apple-touch-icon.png"
        || path == "/manifest.webmanifest"
}

fn routes(database: Database) -> Router {
    Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route("/device", get(profile))
        .route(
            "/settings/{section}",
            get(read_settings).put(update_settings),
        )
        .route("/files/{id}/content", get(content))
        .merge(crate::app_log::routes())
        .merge(crate::app_update::routes())
        .merge(crate::source_routes::routes())
        .merge(crate::wd14::routes())
        .merge(crate::duplicates::routes())
        .merge(crate::duplicate_policy::routes())
        .merge(crate::sync::routes())
        .merge(crate::originals::routes())
        .merge(crate::photos::routes())
        .merge(crate::native_share::routes())
        .merge(crate::backup::routes())
        .merge(crate::boorus::routes())
        .merge(crate::cache::routes())
        .merge(crate::explore::routes())
        .merge(crate::tags::routes())
        .merge(crate::tag_import::routes())
        .merge(crate::files::routes())
        .merge(crate::read_history::routes())
        .merge(crate::favorites::routes())
        .merge(crate::subscriptions::routes())
        .merge(crate::subscription_feed::routes())
        .merge(crate::best_quality::routes())
        // Upload routes raise this with their own, inner limit.
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(database)
}

async fn local_request(request: Request, next: Next, authority: String) -> Response {
    let headers = request.headers();
    let origin = format!("http://{authority}");
    let host_valid = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        == Some(authority.as_str());
    let origin_valid = headers
        .get(header::ORIGIN)
        .is_none_or(|value| value.to_str().ok() == Some(origin.as_str()));
    let site_valid = headers
        .get("sec-fetch-site")
        .is_none_or(|value| value == "same-origin" || value == "none");
    if !host_valid || !origin_valid || !site_valid {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Open GoonCave on this device to use its library."})),
        )
            .into_response();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // Handlers that serve cacheable files set their own policy.
    response
        .headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' https: data: blob:; media-src 'self' https: blob:; connect-src 'self'"));
    response
}

async fn profile(State(database): State<Database>) -> Result<Json<Value>> {
    Ok(Json(json!({"user": database.profile().await?})))
}

async fn read_settings(
    State(database): State<Database>,
    Path(section): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(
        database
            .call(move |connection| settings::read(connection, &section))
            .await?,
    ))
}

async fn update_settings(
    State(database): State<Database>,
    Path(section): Path<String>,
    payload: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(patch) = payload.map_err(|_| {
        Error::Invalid("Send valid JSON settings with Content-Type application/json.".into())
    })?;
    let limit_changed = section == "extra" && patch.get("cacheLimitGb").is_some();
    let best_quality_on = section == "extra" && patch.get("keepBestQuality") == Some(&json!(true));
    let updated = database
        .call(move |connection| settings::update(connection, &section, patch))
        .await?;
    if best_quality_on {
        crate::best_quality::wake();
    }
    // The new limit is saved either way; the next write trims again.
    if limit_changed {
        if let Err(error) = crate::cache::evict(&database).await {
            eprintln!("[developer] Cannot fit the cache to its new limit: {error}");
        }
    }
    Ok(Json(updated))
}

pub async fn unavailable() -> Error {
    Error::Unavailable("This feature is not available in this development build. You can use Appearance, Extra, Shortcuts and Blacklist settings.")
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        if let Error::Refused { code, message } = &self {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": message, "code": code})),
            )
                .into_response();
        }
        let (status, message) = match &self {
            Error::Invalid(message) => (StatusCode::BAD_REQUEST, message.as_str()),
            Error::Unavailable(message) => (StatusCode::NOT_IMPLEMENTED, *message),
            Error::Remote(message) => {
                eprintln!("A site request failed: {message}");
                (StatusCode::BAD_GATEWAY, message.as_str())
            }
            Error::Gone(message) => (StatusCode::GONE, message.as_str()),
            _ => {
                eprintln!("Core storage operation failed: {self}");
                (StatusCode::INTERNAL_SERVER_ERROR, "GoonCave could not read or save data. Check free disk space and folder permissions, then try again.")
            }
        };
        (status, Json(json!({"error": message}))).into_response()
    }
}

#[cfg(test)]
mod tests;
