//! Updates through the Flatpak portal, which installs a new version of the app that asks for it.
//! It needs no permission in the manifest: every sandbox may talk to the portals. The system asks
//! the person to allow it the first time, and only while the GoonCave window has the focus.
use super::*;
use futures_util::StreamExt;
use gooncave_core::{app_update::Updater, eprintln};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value as Variant};

type Options = HashMap<&'static str, Variant<'static>>;
type Info = HashMap<String, OwnedValue>;

#[zbus::proxy(
    interface = "org.freedesktop.portal.Flatpak",
    default_service = "org.freedesktop.portal.Flatpak",
    default_path = "/org/freedesktop/portal/Flatpak"
)]
trait Flatpak {
    fn create_update_monitor(&self, options: Options) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.portal.Flatpak.UpdateMonitor",
    default_service = "org.freedesktop.portal.Flatpak",
    assume_defaults = false
)]
trait UpdateMonitor {
    fn update(&self, parent_window: &str, options: Options) -> zbus::Result<()>;
    fn close(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn progress(&self, info: Info) -> zbus::Result<()>;
}

/// One `Progress` signal of the portal.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Running(u8),
    Empty,
    Done,
    Failed(String),
}

pub(super) fn step(info: &Info) -> Step {
    let number = |name: &str| {
        info.get(name)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or_default()
    };
    match number("status") {
        0 => {
            // The app and its runtime are separate operations, each counting to 100.
            let operations = number("n_ops").max(1);
            let done = number("op")
                .saturating_mul(100)
                .saturating_add(number("progress"));
            Step::Running((done / operations).min(100) as u8)
        }
        1 => Step::Empty,
        2 => Step::Done,
        _ => Step::Failed(
            info.get("error_message")
                .and_then(|value| <&str>::try_from(value).ok())
                .unwrap_or("the portal gave no reason")
                .to_owned(),
        ),
    }
}

// An empty transaction can also mean the software center already updated this sandbox's app.
pub(super) fn app_commit(info: &str) -> Result<&str, String> {
    info.lines()
        .find_map(|line| line.strip_prefix("app-commit="))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Flatpak did not report the app commit".to_owned())
}

async fn already_updated() -> Result<bool, String> {
    let running = tokio::fs::read_to_string("/.flatpak-info")
        .await
        .map_err(|e| e.to_string())?;
    let installed = tokio::process::Command::new("flatpak-spawn")
        .args(["--latest-version", "grep", "^app-commit=", "/.flatpak-info"])
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !installed.status.success() {
        return Err(format!(
            "Cannot check the installed Flatpak ({})",
            installed.status
        ));
    }
    Ok(app_commit(&running)? != app_commit(&String::from_utf8_lossy(&installed.stdout))?)
}

async fn install(progress: Box<dyn Fn(u8) + Send + Sync>) -> zbus::Result<Result<bool, String>> {
    // The portal ends the update when this connection closes, so it lives until the last signal.
    let connection = zbus::Connection::session().await?;
    let path = FlatpakProxy::new(&connection)
        .await?
        .create_update_monitor(Options::new())
        .await?;
    let monitor = UpdateMonitorProxy::new(&connection, path).await?;
    let mut owners = monitor.inner().receive_owner_changed().await?;
    let mut signals = monitor.receive_progress().await?;
    monitor.update("", Options::new()).await?;
    let result = loop {
        let signal = tokio::select! {
            _ = owners.next() => return Ok(Err("the Flatpak portal disconnected".to_owned())),
            signal = signals.next() => signal,
        };
        let Some(signal) = signal else {
            break Err("the portal stopped answering".to_owned());
        };
        match step(&signal.args()?.info) {
            Step::Running(percent) => progress(percent),
            Step::Empty => break already_updated().await,
            Step::Done => break Ok(true),
            Step::Failed(error) => break Err(error),
        }
    };
    if let Err(error) = monitor.close().await {
        eprintln!("[developer] Cannot close the update monitor: {error}");
    }
    Ok(result)
}

pub(super) struct Portal;

impl Updater for Portal {
    fn install(&self, progress: Box<dyn Fn(u8) + Send + Sync>) -> Pending<bool> {
        Box::pin(async move {
            install(progress)
                .await
                .unwrap_or_else(|error| Err(error.to_string()))
        })
    }

    fn restart(&self) {
        send(&json!({"restart": true}));
    }
}
