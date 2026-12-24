//! Whether GitHub has a newer GoonCave than the one running, for the update notice, the dot on the
//! menu and the row in Settings. Only the published releases count: drafts are not listed by
//! GitHub's API. Where a shell registers an [`Updater`], the app installs the version itself.

use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex, Once, OnceLock},
    time::Duration,
};

use crate::{
    browser::Pending,
    cache::{self, Keep},
    db::Database,
    Error, Result,
};

const LATEST: &str = "https://api.github.com/repos/lu-scot/gooncave/releases/latest";
const RELEASES: &str = "https://github.com/lu-scot/gooncave/releases";
const TIMEOUT: Duration = Duration::from_secs(10);

/// Installs a published version over the running app.
pub trait Updater: Send + Sync {
    /// Installs the newest version while the app keeps running, passing the percent done to
    /// `progress`. False when there was nothing to install yet.
    fn install(&self, progress: Box<dyn Fn(u8) + Send + Sync>) -> Pending<bool>;
    /// Closes the app and opens the installed version.
    fn restart(&self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum Install {
    Idle,
    Installing {
        percent: u8,
    },
    Ready,
    /// GitHub has the version, the place this app updates from does not yet.
    NotReadyYet,
    Failed,
}

struct Installer {
    updater: Box<dyn Updater>,
    install: Mutex<Install>,
    restart: Once,
}

impl Installer {
    fn new(updater: Box<dyn Updater>) -> Arc<Self> {
        Arc::new(Self {
            updater,
            install: Mutex::new(Install::Idle),
            restart: Once::new(),
        })
    }

    fn state(&self) -> Install {
        *self.install.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set(&self, install: Install) {
        *self.install.lock().unwrap_or_else(|p| p.into_inner()) = install;
    }

    /// Starts an install in the background, unless one runs or has finished.
    fn start(self: &Arc<Self>) -> Install {
        {
            let mut install = self.install.lock().unwrap_or_else(|p| p.into_inner());
            if matches!(*install, Install::Installing { .. } | Install::Ready) {
                return *install;
            }
            *install = Install::Installing { percent: 0 };
        }
        let installer = self.clone();
        tokio::spawn(async move {
            let shown = installer.clone();
            let progress = Box::new(move |percent| shown.set(Install::Installing { percent }));
            installer.set(match installer.updater.install(progress).await {
                Ok(true) => Install::Ready,
                Ok(false) => {
                    eprintln!("[developer] GitHub has a newer version, but there is no update to install yet");
                    Install::NotReadyYet
                }
                Err(error) => {
                    eprintln!("[developer] Cannot install the new version: {error}");
                    Install::Failed
                }
            });
        });
        self.state()
    }

    fn restart(&self) -> Result<()> {
        if self.state() != Install::Ready {
            return Err(Error::Invalid(
                "There is no installed update to restart into.".into(),
            ));
        }
        self.restart.call_once(|| self.updater.restart());
        Ok(())
    }
}

static INSTALLER: OnceLock<Arc<Installer>> = OnceLock::new();

/// Registers the shell's updater once at startup; later calls are ignored.
pub fn register(updater: Box<dyn Updater>) {
    let _ = INSTALLER.set(Installer::new(updater));
}

fn installer() -> Result<&'static Arc<Installer>> {
    INSTALLER.get().ok_or(Error::Unavailable(
        "This GoonCave cannot install updates by itself. Open the releases page to get the new version.",
    ))
}

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/update", get(update))
        .route(
            "/update/install",
            get(|| async { Ok::<_, Error>(Json(installer()?.state())) })
                .post(|| async { Ok::<_, Error>(Json(installer()?.start())) }),
        )
        .route(
            "/update/restart",
            post(|| async {
                installer()?.restart()?;
                Ok::<_, Error>(Json(json!({ "restarting": true })))
            }),
        )
}

async fn update(State(db): State<Database>) -> Json<Value> {
    let current = crate::app_log::version();
    // A build made by hand has no version to compare.
    let latest = match parse(current) {
        Some(_) => {
            match cache::remember(&db, "app-update", Keep::Revalidate(cache::DAY), latest).await {
                Ok(answer) => Some(answer),
                Err(error) => {
                    eprintln!("[developer] Cannot check GitHub for a newer version: {error}");
                    None
                }
            }
        }
        None => None,
    };
    Json(answer(current, latest.as_ref(), INSTALLER.get().is_some()))
}

/// What the app shows about `latest`, GitHub's latest release, or `None` when it is unknown.
fn answer(current: &str, latest: Option<&Value>, installs: bool) -> Value {
    let field = |name| latest.and_then(|release| release[name].as_str());
    let tag = field("tag_name");
    json!({
        "current": current,
        "latest": tag,
        "newer": tag.is_some_and(|tag| newer(tag, current)),
        "notes": field("body").unwrap_or_default(),
        "installs": installs,
        "url": RELEASES,
    })
}

async fn latest() -> Result<Value> {
    let failed = |error: reqwest::Error| Error::Remote(format!("GitHub did not answer: {error}"));
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("GoonCave")
        .build()
        .map_err(failed)?
        .get(LATEST)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?
        .json()
        .await
        .map_err(failed)
}

fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim_start_matches('v').split('.').map(str::parse);
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) => Some((major, minor, patch)),
        _ => None,
    }
}

fn newer(latest: &str, current: &str) -> bool {
    matches!((parse(latest), parse(current)), (Some(latest), Some(current)) if latest > current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn only_a_higher_release_tag_is_newer() {
        assert!(newer("v1.10.0", "1.9.3"));
        assert!(newer("v2.0.0", "1.12.4"));
        assert!(!newer("v1.9.3", "1.9.3"));
        assert!(!newer("v1.9.2", "1.9.3"));
        assert!(!newer("v1.9.3", "development"));
        assert!(!newer("nightly", "1.9.3"));
    }

    #[test]
    fn an_unreachable_github_reports_no_newer_version() {
        let shown = answer("1.9.3", None, true);
        assert_eq!(shown["newer"], false);
        assert_eq!(shown["latest"], Value::Null);
    }

    #[test]
    fn a_newer_release_comes_with_its_notes() {
        let release = json!({"tag_name": "v1.10.0", "body": "**New**\n- A thing"});
        let shown = answer("1.9.3", Some(&release), false);
        assert_eq!(shown["newer"], true);
        assert_eq!(shown["notes"], "**New**\n- A thing");
        assert_eq!(shown["installs"], false);
        // GitHub sends null for a release without notes.
        let bare = json!({"tag_name": "v1.10.0", "body": null});
        assert_eq!(answer("1.9.3", Some(&bare), false)["notes"], "");
    }

    /// Answers each install with the next of `results`, after reporting 40%.
    struct Fake {
        results: Mutex<Vec<std::result::Result<bool, String>>>,
        go: Arc<tokio::sync::Semaphore>,
        restarts: Arc<AtomicUsize>,
    }

    impl Updater for Fake {
        fn install(&self, progress: Box<dyn Fn(u8) + Send + Sync>) -> Pending<bool> {
            let result = self.results.lock().unwrap().remove(0);
            let go = self.go.clone();
            Box::pin(async move {
                progress(40);
                go.acquire().await.unwrap().forget();
                result
            })
        }
        fn restart(&self) {
            self.restarts.fetch_add(1, Ordering::Relaxed);
        }
    }

    async fn reaches(installer: &Installer, wanted: Install) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while installer.state() != wanted {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("still {:?}, not {wanted:?}", installer.state()));
    }

    #[tokio::test]
    async fn a_failed_install_can_be_tried_again_and_only_a_finished_one_restarts() {
        let go = Arc::new(tokio::sync::Semaphore::new(0));
        let restarts = Arc::new(AtomicUsize::new(0));
        let installer = Installer::new(Box::new(Fake {
            results: Mutex::new(vec![Err("offline".into()), Ok(false), Ok(true)]),
            go: go.clone(),
            restarts: restarts.clone(),
        }));

        for outcome in [Install::Failed, Install::NotReadyYet, Install::Ready] {
            assert!(installer.restart().is_err());
            installer.start();
            reaches(&installer, Install::Installing { percent: 40 }).await;
            // A second click while it runs must not start another install.
            assert_eq!(installer.start(), Install::Installing { percent: 40 });
            go.add_permits(1);
            reaches(&installer, outcome).await;
        }

        assert_eq!(installer.start(), Install::Ready);
        installer.restart().unwrap();
        installer.restart().unwrap();
        assert_eq!(restarts.load(Ordering::Relaxed), 1);
    }
}
