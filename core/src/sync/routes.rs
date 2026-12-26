//! HTTP routes for the sync settings and status.

use super::*;

// ---- Routes ------------------------------------------------------------------------------

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route(
            "/sync/settings",
            get(get_settings).put(put_settings).delete(disconnect),
        )
        .route(
            "/sync/google",
            get(google_drive::state)
                .post(google_drive::start)
                .delete(google_drive::cancel),
        )
        .route("/activity", post(activity::report).put(activity::save))
        .route("/sync/status", get(status))
        .route("/sync/now", post(sync_now))
}

/// The connected folder without its password or token. `onlyInFolder` counts the files this
/// device can open only from the folder it is or was connected to: with another one they leave
/// the Gallery. Deleted files have already left it. A favorite counts once its site no longer
/// has the post.
fn public(c: &Connection) -> Result<Json<Value>> {
    let saved = connection(c)?;
    let only_in_folder: i64 = c.query_row(
        &format!(
            "SELECT COUNT(DISTINCT f.sha256) FROM files f JOIN folders lf ON lf.id = f.folder_id
             WHERE f.location_type = 'REMOTE' AND f.sha256 NOT IN (SELECT sha256 FROM trash)
               AND NOT EXISTS ({})",
            crate::originals::OFFERED
        ),
        [],
        |r| r.get(0),
    )?;
    let (url, username, has_password, account) = match &saved {
        Some(Saved::Webdav(saved)) => (
            Some(&saved.url),
            Some(&saved.username),
            !saved.password.is_empty(),
            None,
        ),
        Some(Saved::Drive(login)) => (None, None, false, Some(&login.account)),
        None => (None, None, false, None),
    };
    Ok(Json(json!({
        "url": url,
        "username": username,
        "hasPassword": has_password,
        "googleAccount": account,
        "googleAvailable": crate::google::available(),
        "onlyInFolder": only_in_folder,
    })))
}

pub(super) async fn get_settings(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| public(c)).await
}

/// The saved password, only for the server it was saved for: a new address must not receive it.
pub(super) fn saved_password(previous: Option<&Webdav>, url: &str) -> String {
    previous
        .filter(|p| crate::booru_http::same_origin(&p.url, url))
        .map(|p| p.password.clone())
        .unwrap_or_default()
}

/// Connects a WebDAV folder in place of the current one. The password may be left out to keep the saved one on the same server. The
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
    let password = match body.get("password") {
        None | Some(Value::Null) => match db.call(|c| connection(c)).await? {
            Some(Saved::Webdav(previous)) => saved_password(Some(&previous), &url),
            _ => String::new(),
        },
        Some(Value::String(p)) if p.len() <= 512 => p.clone(),
        _ => return Err(invalid()),
    };
    let folder = Folder::webdav(&url, &username, &password)?;
    folder.create_folder(FOLDER).await?;
    google_drive::stop_sign_in(&db.sync);
    let saved = Saved::Webdav(Webdav {
        url,
        username,
        password,
    });
    save_connection(&db, Some(&saved)).await?;
    db.sync.wake.notify_one();
    db.call(|c| public(c)).await
}

pub(super) async fn disconnect(State(db): State<Database>) -> Result<Json<Value>> {
    google_drive::stop_sign_in(&db.sync);
    save_connection(&db, None).await?;
    *db.sync.drive.lock().unwrap_or_else(|p| p.into_inner()) = None;
    db.sync
        .set_status(json!({"state": "off", "lastSyncAt": null, "error": null}));
    db.call(|c| public(c)).await
}

pub(super) async fn status(State(db): State<Database>) -> Json<Value> {
    Json(db.sync.snapshot())
}

pub(super) async fn sync_now(State(db): State<Database>) -> Result<Json<Value>> {
    let configured = db.call(|c| connection(c)).await?.is_some();
    if !configured {
        return Err(Error::Invalid(
            "Connect a sync folder first, then sync.".into(),
        ));
    }
    db.sync.wake.notify_one();
    Ok(Json(json!({"status": "queued"})))
}
