use crate::{
    db::Database,
    source_store::File,
    wd14_model::{self, Model, ARTIFACTS, REVISION},
    wd14_store, Error, Result,
};
use axum::{extract::State, routing::get, Json, Router};
use futures_util::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{watch, Mutex, Notify},
};

mod model;
mod tagging;
use {model::*, tagging::*};

pub(crate) struct Job {
    control: Mutex<()>,
    cancel: watch::Sender<u64>,
    wake: Notify,
    pub(crate) progress: Mutex<Value>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            control: Mutex::new(()),
            cancel: watch::channel(0).0,
            wake: Notify::new(),
            progress: Mutex::new(
                json!({"state":"idle","downloadedBytes":0,"failed":0,"error":null}),
            ),
        }
    }
}

pub(crate) fn routes() -> Router<Database> {
    Router::new().route("/tagging", get(status).put(toggle))
}

pub(crate) async fn status(State(db): State<Database>) -> Result<Json<Value>> {
    let (enabled, total, completed) = db
        .call(|c| {
            let (total, completed) = wd14_store::counts(c, crate::media::unreadable_extensions())?;
            Ok((wd14_store::enabled(c)?, total, completed))
        })
        .await?;
    let progress = db.wd14.progress.lock().await.clone();
    Ok(Json(
        json!({"available":wd14_model::available(),"enabled":enabled,"modelBytes":wd14_model::model_bytes(),"model":wd14_model::REPOSITORY,
        "total":total,"completed":completed,"state":progress["state"],"downloadedBytes":progress["downloadedBytes"],"failed":progress["failed"],"error":progress["error"]}),
    ))
}

async fn toggle(State(db): State<Database>, Json(body): Json<Value>) -> Result<Json<Value>> {
    let enabled = body
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("enabled"))
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::Invalid("Choose whether to enable automatic tagging.".into()))?;
    if enabled && !wd14_model::available() {
        return Err(Error::Unavailable(wd14_model::UNAVAILABLE));
    }
    {
        let _guard = db.wd14.control.lock().await;
        db.call(move |c| wd14_store::set_enabled(c, enabled))
            .await?;
        db.wd14.cancel.send_modify(|n| *n = n.wrapping_add(1));
        *db.wd14.progress.lock().await = json!({"state":if enabled {"starting"} else {"idle"},"downloadedBytes":0,"failed":0,"error":null});
    }
    db.wd14.wake.notify_one();
    status(State(db)).await
}

pub(crate) async fn watch(db: Database) {
    loop {
        let generation = *db.wd14.cancel.borrow();
        let enabled = match db.call(|c| wd14_store::enabled(c)).await {
            Ok(value) => value,
            Err(error) => {
                eprintln!("Cannot read WD14 settings: {error}");
                false
            }
        };
        if enabled && wd14_model::available() {
            // Wait for in-flight CPU work before restarting; stopping never starts a second model.
            if let Err(error) = process(&db, generation).await {
                eprintln!("Automatic tagging: {error}");
                let _guard = db.wd14.control.lock().await;
                if *db.wd14.cancel.borrow() == generation {
                    if let Err(error) = db.call(|c| wd14_store::set_enabled(c, false)).await {
                        eprintln!("Cannot stop failed WD14 job: {error}");
                    }
                    let mut progress = db.wd14.progress.lock().await;
                    progress["state"] = json!("failed");
                    progress["error"] = json!(match error {
                        Error::Io(_) | Error::Sqlite(_) => "Automatic tagging could not read or save its files. Check free space and folder permissions, then enable tagging to retry.".to_owned(),
                        _ => error.to_string(),
                    });
                }
            }
        }
        db.wd14.wake.notified().await;
    }
}

#[cfg(test)]
mod tests;
