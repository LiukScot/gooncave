//! Which folder this device syncs through, and its login. Both stay in this device's database:
//! neither sync nor backups carry them.

use super::*;
use crate::drive::{Drive, Login};

pub(super) struct Webdav {
    pub(super) url: String,
    pub(super) username: String,
    pub(super) password: String,
}

pub(super) enum Saved {
    Webdav(Webdav),
    Drive(Login),
}

impl Saved {
    /// Names the folder: the same address can hold another folder for another user.
    pub(super) fn place(&self) -> String {
        match self {
            Self::Webdav(saved) => format!("{}\n{}", saved.url, saved.username),
            Self::Drive(login) => format!("googleDrive\n{}", login.root),
        }
    }

    fn setting(&self) -> (&'static str, Value) {
        match self {
            Self::Webdav(saved) => (
                CONNECTION_KEY,
                json!({"url": saved.url, "username": saved.username, "password": saved.password}),
            ),
            Self::Drive(login) => (
                DRIVE_KEY,
                json!({"refreshToken": login.refresh_token, "folder": login.root, "account": login.account}),
            ),
        }
    }
}

pub(super) fn connection(c: &Connection) -> Result<Option<Saved>> {
    let text = |value: &Value, name: &str| {
        value[name]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::Storage("invalid sync connection setting".into()))
    };
    let drive = read_setting(c, DRIVE_KEY, &Value::Null)?;
    if !drive.is_null() {
        return Ok(Some(Saved::Drive(Login {
            refresh_token: text(&drive, "refreshToken")?,
            root: text(&drive, "folder")?,
            account: text(&drive, "account")?,
        })));
    }
    let webdav = read_setting(c, CONNECTION_KEY, &Value::Null)?;
    if webdav.is_null() {
        return Ok(None);
    }
    Ok(Some(Saved::Webdav(Webdav {
        url: text(&webdav, "url")?,
        username: text(&webdav, "username")?,
        password: text(&webdav, "password")?,
    })))
}

/// The folder `saved` names. Google Drive keeps one client while it stays connected, with its
/// access and the ids it already looked up.
pub(super) fn open_folder(job: &Job, saved: Saved) -> Result<Folder> {
    let login = match saved {
        Saved::Webdav(saved) => {
            return Folder::webdav(&saved.url, &saved.username, &saved.password)
        }
        Saved::Drive(login) => login,
    };
    let mut current = job.drive.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(drive) = current.as_ref().filter(|drive| drive.login == login) {
        return Ok(Folder::Drive(drive.clone()));
    }
    let drive = Arc::new(Drive::new(login, None)?);
    *current = Some(drive.clone());
    Ok(Folder::Drive(drive))
}

/// Makes `saved` the only folder of this device, or leaves it without one. A folder other than
/// the current one starts from what it holds, not from what the old one held; records still
/// waiting for their files (an import, for one) are kept.
pub(super) async fn save_connection(db: &Database, saved: Option<&Saved>) -> Result<()> {
    let place = saved.map(Saved::place);
    let setting = saved.map(Saved::setting);
    let _running = db.sync.stop_cycle().await;
    let job = db.sync.clone();
    let moved = db
        .call(move |c| {
            let tx = c.transaction()?;
            let moved = place.is_none() || connection(&tx)?.map(|p| p.place()) != place;
            tx.execute(
                "DELETE FROM user_settings WHERE user_id = ?1 AND key IN (?2, ?3)",
                params![OWNER_ID, CONNECTION_KEY, DRIVE_KEY],
            )?;
            if let Some((key, value)) = setting {
                write_setting(&tx, key, &value)?;
            }
            if moved {
                tx.execute("DELETE FROM sync_records WHERE applied = 1", [])?;
                tx.execute("DELETE FROM sync_folder_originals", [])?;
                // The next cycle reads the new folder whole and finds what it lacks.
                tx.execute("DELETE FROM sync_folder_state", [])?;
                tx.execute("DELETE FROM sync_unsent", [])?;
                tx.execute(
                    "DELETE FROM user_settings WHERE user_id = ?1 AND key IN (?2, ?3)",
                    params![OWNER_ID, BACKUP_KEY, activity::GROUP],
                )?;
            }
            tx.commit()?;
            if moved {
                job.set_status(json!({"lastSyncAt":null}));
            }
            Ok(moved)
        })
        .await?;
    if moved {
        db.originals.leave_folder();
    }
    Ok(())
}
