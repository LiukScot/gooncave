//! HTTP routes for the sync settings and status.

use super::*;

// ---- Routes ------------------------------------------------------------------------------

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route(
            "/sync/settings",
            get(get_settings).put(put_settings).delete(disconnect),
        )
        .route("/sync/status", get(status))
        .route("/sync/now", post(sync_now))
}

pub(super) fn public(saved: Option<&Saved>) -> Value {
    match saved {
        Some(saved) => {
            json!({"url": saved.url, "username": saved.username, "hasPassword": !saved.password.is_empty()})
        }
        None => json!({"url": null, "username": null, "hasPassword": false}),
    }
}

pub(super) async fn get_settings(State(db): State<Database>) -> Result<Json<Value>> {
    let saved = db.call(|c| connection(c)).await?;
    Ok(Json(public(saved.as_ref())))
}

/// The saved password, only for the server it was saved for: a new address must not receive it.
pub(super) fn saved_password(previous: Option<&Saved>, url: &str) -> String {
    previous
        .filter(|p| crate::booru_http::same_origin(&p.url, url))
        .map(|p| p.password.clone())
        .unwrap_or_default()
}

/// Connects a folder. The password may be left out to keep the saved one on the same server. The
/// folder is checked before anything is saved.
pub(super) async fn put_settings(
    State(db): State<Database>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let invalid =
        || Error::Invalid("Send the folder address, a user name and optionally a password.".into());
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let url = body["url"]
        .as_str()
        .filter(|u| !u.trim().is_empty() && u.len() <= 2048)
        .ok_or_else(invalid)?
        .trim()
        .to_owned();
    let username = body["username"]
        .as_str()
        .filter(|u| u.len() <= 512)
        .ok_or_else(invalid)?
        .to_owned();
    let previous = db.call(|c| connection(c)).await?;
    let password = match body.get("password") {
        None | Some(Value::Null) => saved_password(previous.as_ref(), &url),
        Some(Value::String(p)) if p.len() <= 512 => p.clone(),
        _ => return Err(invalid()),
    };
    let folder = Folder::new(&url, &username, &password)?;
    folder.create_folder(FOLDER).await?;
    let saved = Saved {
        url,
        username,
        password,
    };
    // The same address can hold another folder for another user.
    let moved = previous
        .as_ref()
        .is_none_or(|p| p.url != saved.url || p.username != saved.username);
    let value = json!({"url": saved.url, "username": saved.username, "password": saved.password});
    let running = db.sync.running.lock().await;
    db.call(move |c| {
        let tx = c.transaction()?;
        write_setting(&tx, CONNECTION_KEY, &value)?;
        // Another folder starts from what it holds, not from what the old one held. Records
        // still waiting for their files (an import, for one) are kept.
        if moved {
            tx.execute("DELETE FROM sync_records WHERE applied = 1", [])?;
            tx.execute("DELETE FROM sync_folder_originals", [])?;
            tx.execute(
                "DELETE FROM user_settings WHERE user_id = ?1 AND key = ?2",
                params![OWNER_ID, BACKUP_KEY],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    drop(running);
    db.sync.wake.notify_one();
    Ok(Json(public(Some(&saved))))
}

pub(super) async fn disconnect(State(db): State<Database>) -> Result<Json<Value>> {
    let _running = db.sync.running.lock().await;
    db.call(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "DELETE FROM user_settings WHERE user_id = ?1 AND key IN (?2, ?3)",
            params![OWNER_ID, CONNECTION_KEY, BACKUP_KEY],
        )?;
        tx.execute("DELETE FROM sync_records WHERE applied = 1", [])?;
        tx.execute("DELETE FROM sync_folder_originals", [])?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    db.sync
        .set_status(json!({"state": "off", "lastSyncAt": null, "error": null}));
    Ok(Json(public(None)))
}

pub(super) async fn status(State(db): State<Database>) -> Json<Value> {
    Json(db.sync.snapshot())
}

pub(super) async fn sync_now(State(db): State<Database>) -> Result<Json<Value>> {
    let configured = db.call(|c| connection(c)).await?.is_some();
    if !configured {
        return Err(Error::Invalid(
            "Connect a WebDAV folder first, then sync.".into(),
        ));
    }
    db.sync.wake.notify_one();
    Ok(Json(json!({"status": "queued"})))
}
