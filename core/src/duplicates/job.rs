//! The duplicate scan job and its HTTP routes.

use super::*;

pub(crate) struct Job {
    pub(super) state: std::sync::Mutex<Value>,
    pub(super) cancel: std::sync::Mutex<Option<Arc<AtomicBool>>>,
    pub(super) start: Mutex<()>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new(
                json!({"status":"idle","startedAt":null,"updatedAt":now(),
                "progress":null,"result":null,"error":null}),
            ),
            cancel: std::sync::Mutex::new(None),
            start: Mutex::new(()),
        }
    }
}

/// Gives each set of copies a scan found the earliest Library date among them, so a copy that
/// arrived later does not show as new under Newest. Content added again on purpose (`raised_at`)
/// keeps its own date.
pub(super) fn date_copies(c: &Connection, groups: &[Value]) -> Result<()> {
    for group in groups {
        let ids = group["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        for id in &ids {
            let raised: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM files f JOIN files r ON r.sha256 = f.sha256
                 WHERE f.id = ?1 AND r.raised_at IS NOT NULL)",
                [id],
                |r| r.get(0),
            )?;
            if !raised {
                crate::duplicate_policy::keep_oldest_place(c, id, &ids)?;
            }
        }
    }
    Ok(())
}

pub(super) fn now() -> String {
    iso_millis(std::time::SystemTime::now())
}

impl Job {
    pub(crate) fn snapshot(&self) -> Value {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub(super) fn update(&self, patch: Value) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        for (key, value) in patch.as_object().into_iter().flatten() {
            state[key] = value.clone();
        }
        state["updatedAt"] = json!(now());
    }
}

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/duplicates/scan/start", post(start))
        .route("/duplicates/scan/status", get(status))
        .route("/duplicates/scan/cancel", post(cancel))
}

pub(super) async fn start(State(db): State<Database>, body: Bytes) -> Result<Json<Value>> {
    let body = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| Error::Invalid("Invalid duplicate scan options.".into()))?
    };
    let options = Options::parse(&body)?;
    let _guard = db.duplicates.start.lock().await;
    if db.duplicates.snapshot()["status"] == "running" {
        return Ok(Json(
            json!({"status":"busy","state":db.duplicates.snapshot()}),
        ));
    }
    let flag = Arc::new(AtomicBool::new(false));
    *db.duplicates
        .cancel
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(flag.clone());
    db.duplicates.update(
        // The last result stays until this one replaces it, so the gallery keeps its stacks meanwhile.
        json!({"status":"running","startedAt":now(),"error":null,
        "progress":progress("preparing",0,0,0,0,0,"Preparing duplicate scan".into())}),
    );
    let worker = db.clone();
    tokio::spawn(async move {
        let job = worker.duplicates.clone();
        let result = find(
            &worker,
            &options,
            |p| job.update(json!({"progress": p})),
            &flag,
        )
        .await;
        // Cleared while the status still says running, so no newer scan has stored its flag yet.
        *job.cancel.lock().unwrap_or_else(|p| p.into_inner()) = None;
        match result {
            _ if flag.load(Ordering::Relaxed) => {
                job.update(json!({"status":"error","error":"Scan cancelled"}))
            }
            Ok(result) => {
                let groups = result["groups"].as_array().cloned().unwrap_or_default();
                if let Err(error) = worker.call(move |c| date_copies(c, &groups)).await {
                    eprintln!("[developer] The copies the duplicate scan found kept their own Library dates: {error}");
                }
                job.update(json!({"status":"done","result":result,"error":null}))
            }
            Err(error) => {
                eprintln!("Duplicate scan failed: {error}");
                job.update(json!({"status":"error","error":error.to_string()}));
            }
        }
    });
    Ok(Json(
        json!({"status":"started","state":db.duplicates.snapshot()}),
    ))
}

/// A finished scan says `stale` once the library changed after it started, so the gallery can
/// start a new one instead of leaving later copies unstacked. Only then: a running scan is
/// polled often, and the gallery waits for it anyway.
pub(super) async fn status(State(db): State<Database>) -> Result<Json<Value>> {
    let mut state = db.duplicates.snapshot();
    if state["status"] == "done" {
        let stamp = db.call(|c| library_stamp(c)).await?;
        state["stale"] = json!(state["result"]["libraryStamp"] != stamp.as_str());
    }
    Ok(Json(state))
}

pub(super) async fn cancel(State(db): State<Database>) -> Json<Value> {
    match db
        .duplicates
        .cancel
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
    {
        Some(flag) => {
            flag.store(true, Ordering::Relaxed);
            Json(json!({"status":"cancelled"}))
        }
        None => Json(json!({"status":"idle"})),
    }
}
