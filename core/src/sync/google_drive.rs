//! Connecting Google Drive: one sign-in at a time, which the Settings page follows.

use super::*;
use crate::{drive::Drive, google};

/// The sign-in the person started last.
#[derive(Default)]
pub(crate) struct SignIn {
    /// Counts the sign-ins, so one that was replaced cannot report over the next.
    number: u64,
    task: Option<tokio::task::AbortHandle>,
    waiting: bool,
    error: Option<String>,
}

fn current(job: &Job) -> std::sync::MutexGuard<'_, SignIn> {
    job.sign_in.lock().unwrap_or_else(|p| p.into_inner())
}

/// Stops a sign-in that still waits for the person. Returns the number of the next one.
pub(super) fn stop_sign_in(job: &Job) -> u64 {
    let mut sign_in = current(job);
    if let Some(task) = sign_in.task.take() {
        task.abort();
    }
    *sign_in = SignIn {
        number: sign_in.number + 1,
        ..SignIn::default()
    };
    sign_in.number
}

fn public(job: &Job) -> Value {
    let sign_in = current(job);
    json!({"waiting": sign_in.waiting, "error": sign_in.error})
}

/// Starts a sign-in. The answer's `open` is the page to open in the browser; it is null when the
/// system shows the page itself. The folder connected now stays connected until this ends well.
pub(super) async fn start(State(db): State<Database>) -> Result<Json<Value>> {
    let number = stop_sign_in(&db.sync);
    let google::SignIn { open, granted } = google::sign_in().await?;
    let job = db.sync.clone();
    let mut sign_in = current(&job);
    // Another sign-in, or a WebDAV folder, came first.
    if sign_in.number != number {
        return Err(Error::Invalid(
            "Another connection started meanwhile. Try again.".into(),
        ));
    }
    sign_in.waiting = true;
    let task = tokio::spawn(async move {
        let result = async {
            match granted.await? {
                Some(granted) => connect(&db, granted).await,
                None => Ok(()),
            }
        }
        .await;
        let mut sign_in = current(&db.sync);
        if sign_in.number != number {
            return;
        }
        sign_in.waiting = false;
        if let Err(error) = result {
            eprintln!("Google Drive was not connected: {error}");
            sign_in.error = Some(error.to_string());
        }
    });
    sign_in.task = Some(task.abort_handle());
    drop(sign_in);
    Ok(Json(json!({"open": open})))
}

async fn connect(db: &Database, granted: google::Granted) -> Result<()> {
    let drive = Arc::new(Drive::connect(granted).await?);
    save_connection(db, Some(&Saved::Drive(drive.login.clone()))).await?;
    *db.sync.drive.lock().unwrap_or_else(|p| p.into_inner()) = Some(drive);
    db.sync.wake.notify_one();
    Ok(())
}

pub(super) async fn state(State(db): State<Database>) -> Json<Value> {
    Json(public(&db.sync))
}

pub(super) async fn cancel(State(db): State<Database>) -> Json<Value> {
    stop_sign_in(&db.sync);
    Json(public(&db.sync))
}
