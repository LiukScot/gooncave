use super::*;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(super) const GROUP: &str = "activity.group";
const INSTALLATION: &str = "activity.installation";
const SENT: &str = "activity.sent";

pub(crate) const CONSENT: &str = "activity.consent";

pub(super) async fn save(
    State(db): State<Database>,
    Json(allowed): Json<bool>,
) -> Result<Json<bool>> {
    db.call(move |c| write_setting(c, CONSENT, &json!(allowed)))
        .await?;
    Ok(Json(allowed))
}

pub(super) fn parse_seed(value: &Value) -> Option<Uuid> {
    value
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| id.get_version_num() == 4)
}

fn seed(c: &Connection, key: &str) -> Result<Uuid> {
    let value = read_setting(c, key, &Value::Null)?;
    if value.is_null() {
        let id = Uuid::new_v4();
        write_setting(c, key, &json!(id.to_string()))?;
        return Ok(id);
    }
    parse_seed(&value).ok_or_else(|| Error::Storage("Invalid statistics identifier".into()))
}

fn event(c: &Connection, day: &str, linked: bool) -> Result<Value> {
    let daily = |key| -> Result<String> {
        let id = seed(c, key)?;
        let digest = Sha256::digest(format!("{key}:{day}:{id}"));
        Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
    };
    Ok(json!({
        "day": day,
        "installation": daily(INSTALLATION)?,
        "group": linked.then(|| daily(GROUP)).transpose()?,
    }))
}

fn pending(c: &Connection, job: &Job, day: &str) -> Result<Value> {
    if read_setting(c, CONSENT, &Value::Null)? != true {
        return Ok(json!("disabled"));
    }
    let linked = connection(c)?.is_some();
    if linked && !job.snapshot()["lastSyncAt"].is_string() {
        return Ok(json!("pending"));
    }
    let payload = event(c, day, linked)?;
    if read_setting(c, SENT, &Value::Null)? == payload {
        return Ok(json!("sent"));
    }
    Ok(payload)
}

pub(super) async fn report(
    State(db): State<Database>,
    Json(choice): Json<bool>,
) -> Result<Json<Value>> {
    let Some(url) = option_env!("GOONCAVE_ACTIVITY_URL").filter(|url| url.starts_with("https://"))
    else {
        return Ok(Json(json!("unconfigured")));
    };
    if !choice || cfg!(debug_assertions) || cfg!(test) {
        return Ok(Json(json!("disabled")));
    }
    let day = chrono::Utc::now().date_naive().to_string();
    let job = db.sync.clone();
    let payload = db.call(move |c| pending(c, &job, &day)).await?;
    if payload.is_string() {
        return Ok(Json(payload));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| Error::Storage("Could not start usage reporting".into()))?;
    match client.post(url).json(&payload).send().await {
        Ok(response) if response.status() == reqwest::StatusCode::NO_CONTENT => {
            db.call(move |c| write_setting(c, SENT, &payload)).await?;
            Ok(Json(json!("sent")))
        }
        _ => Ok(Json(json!("pending"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stale_windows_cannot_report_after_withdrawal() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        assert!(!SHARED_SETTINGS.contains(&CONSENT));
        assert!(db.profile().await.unwrap()["statistics"].is_null());
        for allowed in [true, false] {
            let Json(saved) = save(State(db.clone()), Json(allowed)).await.unwrap();
            assert_eq!(saved, allowed);
            assert_eq!(db.profile().await.unwrap()["statistics"], allowed);
            let job = db.sync.clone();
            let report = db
                .call(move |c| pending(c, &job, "2026-12-25"))
                .await
                .unwrap();
            assert_eq!(report.is_object(), allowed);
            if !allowed {
                assert_eq!(report, "disabled");
            }
        }
    }

    #[tokio::test]
    async fn daily_ids_are_separate_and_only_the_group_travels() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data"), &dir.path().join("library")).unwrap();
        db.call(|c| {
            let first = event(c, "2026-12-25", false)?;
            assert!(first["group"].is_null());
            assert!(read_setting(c, GROUP, &Value::Null)?.is_null());
            let linked = event(c, "2026-12-25", true)?;
            assert_eq!(first["installation"], linked["installation"]);
            assert_eq!(event(c, "2026-12-25", true)?, linked);
            let next = event(c, "2026-12-26", true)?;
            for field in ["installation", "group"] {
                assert_ne!(linked[field], next[field]);
            }
            assert!(SHARED_SETTINGS.contains(&GROUP));
            assert!(!SHARED_SETTINGS.contains(&INSTALLATION));
            assert!(!SHARED_SETTINGS.contains(&SENT));
            write_setting(c, INSTALLATION, &json!(Uuid::new_v4().to_string()))?;
            let other = event(c, "2026-12-25", true)?;
            assert_eq!(linked["group"], other["group"]);
            assert_ne!(linked["installation"], other["installation"]);
            write_setting(c, GROUP, &json!("invalid"))?;
            assert!(event(c, "2026-12-25", true).is_err());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn two_installations_in_one_folder_share_only_the_daily_group() {
        use crate::sync::tests::{serve, Device};
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sync(Trigger::Full).await;
        let first = a.db.call(|c| event(c, "2026-12-25", true)).await.unwrap();
        a.sync(Trigger::Full).await;
        let b = Device::open(&url, &[]).await;
        b.sync(Trigger::Full).await;
        let second = b.db.call(|c| event(c, "2026-12-25", true)).await.unwrap();
        assert_eq!(first["group"], second["group"]);
        assert_ne!(first["installation"], second["installation"]);
    }

    #[tokio::test]
    async fn moving_folders_forgets_the_old_group_and_sync_time() {
        use crate::sync::tests::{serve, Device};
        let (url, _) = serve().await;
        let a = Device::open(&url, &[]).await;
        a.sync(Trigger::Full).await;
        a.db.call(|c| event(c, "2026-12-25", true)).await.unwrap();
        a.db.sync.set_status(json!({"lastSyncAt":"2026-12-25"}));
        let next = Saved::Webdav(super::super::connection::Webdav {
            url: format!("{url}/other"),
            username: String::new(),
            password: String::new(),
        });
        super::super::connection::save_connection(&a.db, Some(&next))
            .await
            .unwrap();
        assert!(a.db.sync.snapshot()["lastSyncAt"].is_null());
        assert!(a
            .db
            .call(|c| read_setting(c, GROUP, &Value::Null))
            .await
            .unwrap()
            .is_null());
    }
}
