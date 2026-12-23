//! The sync folder in Google Drive. Drive has no paths, allows several files with one name and
//! cannot refuse a write that would replace someone else's: a write adds a new file and then
//! deletes only the versions it replaces, so two uploads at once leave two files and the next
//! device merges both. GoonCave sees only the files it made, on any device of the same account.

use crate::{
    google::{self, Access, Endpoints},
    remote_folder::{read_capped, save_hashed, send_moving, Condition, Fetched, Put, STALL},
    Error, Result,
};
use reqwest::{header, Method, RequestBuilder, Response, StatusCode};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};

const PLACE: &str = "Google Drive";
/// The folder's name when GoonCave makes it. The person may rename or move it: its id finds it.
const NAME: &str = "GoonCave";
/// The path of the sync folder in the paths callers use.
const ROOT: &str = "GoonCave/";
const FOLDER_TYPE: &str = "application/vnd.google-apps.folder";
/// Marks the sync folder, so another device of the account finds it under any name.
const MARK: (&str, &str) = ("gooncave", "sync");
const TIMEOUT: Duration = Duration::from_secs(120);
/// The slowest upload of a sync file that is not given up, in bytes a second.
const SLOWEST: u64 = 32 << 10;
/// The waits before asking again when Google is busy. The sync job itself retries every minute.
const WAITS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
/// The most files Google lists in one answer.
const PAGE: &str = "1000";
/// How often a read starts over because another device replaced the file meanwhile.
const READS: usize = 3;

/// What this device keeps of a Google sign-in.
#[derive(Clone, PartialEq)]
pub(crate) struct Login {
    pub(crate) refresh_token: String,
    /// The id of the sync folder.
    pub(crate) root: String,
    /// The account's address, shown in Settings.
    pub(crate) account: String,
}

pub(crate) struct Drive {
    pub(crate) login: Login,
    endpoints: Endpoints,
    client: reqwest::Client,
    transfers: reqwest::Client,
    access: tokio::sync::Mutex<Option<Access>>,
    /// The ids of the folders inside the sync folder, by path.
    folders: Mutex<HashMap<String, String>>,
    /// The ids of the files the last listing of each folder found, by path.
    files: Mutex<HashMap<String, Vec<String>>>,
}

struct Entry {
    id: String,
    name: String,
    created: String,
}

/// `text` inside the quotes of a Drive search.
fn quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

/// The folder and the name of the file at `path`.
fn split(path: &str) -> (&str, &str) {
    path.split_at(path.rfind('/').map_or(0, |at| at + 1))
}

/// The version of a file made of these ids, in the same form whatever order they come in.
fn version(entries: &[Entry]) -> String {
    let mut ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
    ids.sort_unstable();
    ids.join(",")
}

/// The folder every device picks when several made one at the same moment.
fn oldest(entries: Vec<Entry>) -> Option<String> {
    entries
        .into_iter()
        .min_by(|a, b| (&a.created, &a.id).cmp(&(&b.created, &b.id)))
        .map(|entry| entry.id)
}

/// Whether Google asks to try again: it is busy, or this account sent too many requests.
fn busy(status: StatusCode, reason: &str) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
        || matches!(reason, "rateLimitExceeded" | "userRateLimitExceeded")
}

fn refused(status: StatusCode, reason: &str) -> Error {
    eprintln!("Google Drive answered {status}: {reason}");
    Error::Remote(
        match (status, reason) {
            (_, "storageQuotaExceeded") => {
                "Your Google Drive is full. Free some space there, then sync again."
            }
            (StatusCode::UNAUTHORIZED, _)
            | (_, "insufficientPermissions" | "appNotAuthorizedToFile") => {
                "Google Drive no longer lets GoonCave in. Connect Google Drive again."
            }
            _ if busy(status, reason) => "Google Drive is busy. GoonCave tries again by itself.",
            _ => "Google Drive answered with an error. Try again later.",
        }
        .into(),
    )
}

fn gone() -> Error {
    Error::Remote("The GoonCave folder was deleted from Google Drive. Restore it from Drive's trash, or connect Google Drive again to make a new one.".into())
}

/// How long the upload of a sync file of `length` bytes may take.
fn upload_limit(length: u64) -> Duration {
    TIMEOUT + Duration::from_secs(length / SLOWEST)
}

fn stalled() -> Error {
    eprintln!("Google Drive upload stopped moving");
    Error::Remote("The upload to Google Drive stopped. Check the network, then try again.".into())
}

async fn parsed(response: Response) -> Result<Value> {
    response.json().await.map_err(google::unreachable)
}

/// The id Google gave a new file.
async fn id_of(response: Response) -> Result<String> {
    parsed(response).await?["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Remote("Google Drive sent an answer GoonCave cannot read.".into()))
}

impl Drive {
    pub(crate) fn new(login: Login, access: Option<Access>) -> Result<Self> {
        let built = |builder: reqwest::ClientBuilder| {
            builder
                .build()
                .map_err(|error| Error::Storage(error.to_string()))
        };
        Ok(Self {
            login,
            endpoints: google::endpoints(),
            client: built(reqwest::Client::builder().timeout(TIMEOUT))?,
            transfers: built(
                reqwest::Client::builder()
                    .connect_timeout(STALL)
                    .read_timeout(STALL),
            )?,
            access: tokio::sync::Mutex::new(access),
            folders: Mutex::default(),
            files: Mutex::default(),
        })
    }

    /// Signs the device in to the account's sync folder, making the folder when there is none.
    pub(crate) async fn connect(granted: google::Granted) -> Result<Self> {
        let login = Login {
            refresh_token: granted.refresh_token,
            root: String::new(),
            account: String::new(),
        };
        let mut drive = Self::new(login, Some(granted.access))?;
        let about = drive
            .send(|| {
                drive
                    .client
                    .get(format!("{}/about", drive.endpoints.api))
                    .query(&[("fields", "user(emailAddress)")])
            })
            .await?;
        let account = parsed(about).await?["user"]["emailAddress"]
            .as_str()
            .unwrap_or("Google account")
            .to_owned();
        let (key, value) = MARK;
        let search = format!(
            "properties has {{ key='{key}' and value='{value}' }} and mimeType = '{FOLDER_TYPE}' and 'me' in owners and trashed = false"
        );
        let root = drive
            .oldest_or_new(
                &search,
                json!({"name": NAME, "mimeType": FOLDER_TYPE, "properties": {key: value}}),
            )
            .await?;
        drive.login.account = account;
        drive.login.root = root;
        Ok(drive)
    }

    /// The oldest folder `search` finds, or a new one made from `metadata`.
    async fn oldest_or_new(&self, search: &str, metadata: Value) -> Result<String> {
        if let Some(id) = oldest(self.search(search).await?) {
            return Ok(id);
        }
        let made = self
            .send(|| {
                self.client
                    .post(format!("{}/files", self.endpoints.api))
                    .query(&[("fields", "id")])
                    .json(&metadata)
            })
            .await?;
        if made.status() == StatusCode::NOT_FOUND {
            return Err(gone());
        }
        let made = id_of(made).await?;
        // Another device may have made one at the same moment: both take the older.
        Ok(oldest(self.search(search).await?).unwrap_or(made))
    }

    /// The access token, renewed when it ended or when Google refused `rejected`.
    async fn token(&self, rejected: Option<&str>) -> Result<String> {
        let mut access = self.access.lock().await;
        if let Some(access) = &*access {
            if access.fresh() && rejected != Some(access.token.as_str()) {
                return Ok(access.token.clone());
            }
        }
        let renewed = google::refresh(&self.login.refresh_token).await?;
        Ok(access.insert(renewed).token.clone())
    }

    /// Sends the request with access, again after a pause while Google is busy. Returns a
    /// success or a 404; anything else is an error.
    async fn send(&self, request: impl Fn() -> RequestBuilder) -> Result<Response> {
        let mut waits = WAITS.iter();
        let mut token = self.token(None).await?;
        let mut renewed = false;
        loop {
            let response = request()
                .bearer_auth(&token)
                .send()
                .await
                .map_err(google::unreachable)?;
            let status = response.status();
            if status.is_success() || status == StatusCode::NOT_FOUND {
                return Ok(response);
            }
            if status == StatusCode::UNAUTHORIZED && !renewed {
                renewed = true;
                token = self.token(Some(&token)).await?;
                continue;
            }
            let answer: Value = response.json().await.unwrap_or_default();
            let reason = answer["error"]["errors"][0]["reason"]
                .as_str()
                .unwrap_or("no reason")
                .to_owned();
            match waits.next().filter(|_| busy(status, &reason)) {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => return Err(refused(status, &reason)),
            }
        }
    }

    fn file(&self, method: Method, id: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}/files/{id}", self.endpoints.api))
    }

    /// The answer with the content of a file. A large one may take long, so only a transfer that
    /// stops moving fails.
    async fn content(&self, id: &str) -> Result<Response> {
        self.send(|| {
            self.transfers
                .get(format!("{}/files/{id}", self.endpoints.api))
                .query(&[("alt", "media")])
        })
        .await
    }

    /// Everything `search` finds; nothing when it names a folder that no longer exists.
    async fn search(&self, search: &str) -> Result<Vec<Entry>> {
        let mut found = Vec::new();
        let mut page = String::new();
        loop {
            let response = self
                .send(|| {
                    let request = self
                        .client
                        .get(format!("{}/files", self.endpoints.api))
                        .query(&[
                            ("q", search),
                            ("fields", "nextPageToken,files(id,name,createdTime)"),
                            ("pageSize", PAGE),
                        ]);
                    match page.as_str() {
                        "" => request,
                        page => request.query(&[("pageToken", page)]),
                    }
                })
                .await?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(Vec::new());
            }
            let answer = parsed(response).await?;
            for file in answer["files"].as_array().into_iter().flatten() {
                let field = |name: &str| file[name].as_str().map(str::to_owned);
                if let (Some(id), Some(name), Some(created)) =
                    (field("id"), field("name"), field("createdTime"))
                {
                    found.push(Entry { id, name, created });
                }
            }
            match answer["nextPageToken"].as_str() {
                Some(next) => page = next.to_owned(),
                None => return Ok(found),
            }
        }
    }

    /// The files inside the folder `parent`, only those called `name` when given.
    async fn children(&self, parent: &str, name: Option<&str>) -> Result<Vec<Entry>> {
        let named = name.map_or(String::new(), |name| {
            format!("name = '{}' and ", quoted(name))
        });
        self.search(&format!(
            "{named}'{}' in parents and mimeType != '{FOLDER_TYPE}' and trashed = false",
            quoted(parent)
        ))
        .await
    }

    /// Whether the folder exists outside the trash.
    async fn alive(&self, id: &str) -> Result<bool> {
        let response = self
            .send(|| self.file(Method::GET, id).query(&[("fields", "trashed")]))
            .await?;
        Ok(
            response.status() != StatusCode::NOT_FOUND
                && parsed(response).await?["trashed"] != true,
        )
    }

    /// Fails when the sync folder was deleted: an empty answer then does not mean an empty
    /// folder, and uploads would go to the trash.
    async fn check_root(&self) -> Result<()> {
        match self.alive(&self.login.root).await? {
            true => Ok(()),
            false => Err(gone()),
        }
    }

    fn known_folder(&self, path: &str) -> Option<String> {
        if path == ROOT {
            return Some(self.login.root.clone());
        }
        self.folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
            .cloned()
    }

    fn folder_search(&self, path: &str) -> Result<(String, String)> {
        let name = path
            .strip_prefix(ROOT)
            .and_then(|rest| rest.strip_suffix('/'))
            .filter(|name| !name.is_empty() && !name.contains('/'))
            .ok_or_else(|| Error::Storage(format!("invalid Google Drive folder {path}")))?;
        let search = format!(
            "name = '{}' and '{}' in parents and mimeType = '{FOLDER_TYPE}' and trashed = false",
            quoted(name),
            quoted(&self.login.root)
        );
        Ok((name.to_owned(), search))
    }

    fn remember_folder(&self, path: &str, id: &str) {
        self.folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.to_owned(), id.to_owned());
    }

    /// The id of the folder at `path` (ending in `/`), if it exists.
    async fn folder(&self, path: &str) -> Result<Option<String>> {
        if let Some(id) = self.known_folder(path) {
            return Ok(Some(id));
        }
        let (_, search) = self.folder_search(path)?;
        let found = oldest(self.search(&search).await?);
        match &found {
            Some(id) => self.remember_folder(path, id),
            None => self.check_root().await?,
        }
        Ok(found)
    }

    pub(crate) async fn create_folder(&self, path: &str) -> Result<()> {
        if self.folder(path).await?.is_some() {
            return Ok(());
        }
        let (name, search) = self.folder_search(path)?;
        let metadata = json!({"name": name, "mimeType": FOLDER_TYPE, "parents": [self.login.root]});
        let id = self.oldest_or_new(&search, metadata).await?;
        self.remember_folder(path, &id);
        Ok(())
    }

    /// The files called like the end of `path`, which are its versions.
    async fn versions(&self, path: &str) -> Result<Vec<Entry>> {
        let (folder, name) = split(path);
        match self.folder(folder).await? {
            Some(parent) => self.children(&parent, Some(name)).await,
            None => Ok(Vec::new()),
        }
    }

    /// The ids of the files at `path`, from the last listing when it had them.
    async fn ids(&self, path: &str) -> Result<Vec<String>> {
        let known = self
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(path)
            .cloned();
        match known {
            Some(ids) => Ok(ids),
            None => Ok(self
                .versions(path)
                .await?
                .into_iter()
                .map(|entry| entry.id)
                .collect()),
        }
    }

    fn forget(&self, path: &str) {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(path);
    }

    pub(crate) async fn get(&self, path: &str, known: Option<&str>) -> Result<Fetched> {
        'read: for _ in 0..READS {
            let entries = self.versions(path).await?;
            if entries.is_empty() {
                self.check_root().await?;
                return Ok(Fetched::Missing);
            }
            let version = version(&entries);
            if known == Some(version.as_str()) {
                return Ok(Fetched::Unchanged);
            }
            let mut bodies = Vec::with_capacity(entries.len());
            for entry in &entries {
                let response = self.content(&entry.id).await?;
                if response.status() == StatusCode::NOT_FOUND {
                    continue 'read;
                }
                bodies.push(read_capped(response, PLACE, google::unreachable).await?);
            }
            return Ok(Fetched::Found(bodies, Some(version)));
        }
        Err(Error::Remote(
            "Another device kept changing the sync folder. GoonCave will try again shortly.".into(),
        ))
    }

    /// Asks Google for the address that takes the content of a new file at `path`. The file
    /// appears only once its content has all arrived.
    async fn upload_address(&self, path: &str, length: u64) -> Result<String> {
        let (folder, name) = split(path);
        let parent = self.folder(folder).await?.ok_or_else(gone)?;
        let metadata = json!({"name": name, "parents": [parent]});
        let response = self
            .send(|| {
                self.client
                    .post(format!("{}/files", self.endpoints.upload))
                    .query(&[("uploadType", "resumable"), ("fields", "id")])
                    .header("X-Upload-Content-Type", "application/octet-stream")
                    .header("X-Upload-Content-Length", length)
                    .json(&metadata)
            })
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            // The folder was deleted since: the next try looks for it again.
            self.folders
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(folder);
            self.check_root().await?;
        }
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|address| address.to_str().ok())
            .map(str::to_owned)
            .ok_or_else(|| refused(response.status(), "no upload address"))
    }

    /// The id of a finished upload.
    async fn uploaded(&self, response: Response) -> Result<String> {
        let status = response.status();
        if status.is_success() {
            return id_of(response).await;
        }
        let answer: Value = response.json().await.unwrap_or_default();
        let reason = answer["error"]["errors"][0]["reason"].as_str();
        Err(refused(status, reason.unwrap_or("no reason")))
    }

    pub(crate) async fn put(
        &self,
        path: &str,
        body: Vec<u8>,
        condition: Condition<'_>,
    ) -> Result<Put> {
        let replaced: Vec<String> = match condition {
            Condition::Absent => Vec::new(),
            Condition::Matches(version) => version.split(',').map(str::to_owned).collect(),
            Condition::Any => {
                let versions = self.versions(path).await?;
                versions.into_iter().map(|entry| entry.id).collect()
            }
        };
        let length = body.len() as u64;
        let address = self.upload_address(path, length).await?;
        let response = self
            .client
            .put(address)
            .timeout(upload_limit(length))
            .body(body)
            .send()
            .await
            .map_err(google::unreachable)?;
        let id = self.uploaded(response).await?;
        for old in replaced {
            // The new file holds everything the old one did, so a leftover is only merged again.
            if let Err(error) = self.remove(&old).await {
                eprintln!("[developer] Cannot delete a replaced sync file: {error}");
            }
        }
        Ok(Put::Written(Some(id)))
    }

    /// A second device uploading the same file at the same moment leaves two equal files, which
    /// [`Self::delete`] removes together.
    pub(crate) async fn put_file(&self, path: &str, local: &Path) -> Result<()> {
        let listed = self
            .files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(path);
        if listed {
            return Ok(());
        }
        let length = tokio::fs::metadata(local).await?.len();
        let address = self.upload_address(path, length).await?;
        let request = self.client.put(address);
        let response = send_moving(request, local, STALL, stalled, google::unreachable).await?;
        let id = self.uploaded(response).await?;
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path.to_owned(), vec![id]);
        Ok(())
    }

    pub(crate) async fn download_request(
        &self,
        path: &str,
    ) -> Result<(String, Vec<(String, String)>)> {
        let ids = self.ids(path).await?;
        let id = ids
            .first()
            .ok_or_else(|| Error::Remote("This file is no longer in Google Drive.".into()))?;
        let token = self.token(None).await?;
        Ok((
            format!("{}/files/{id}?alt=media", self.endpoints.api),
            vec![("authorization".into(), format!("Bearer {token}"))],
        ))
    }

    pub(crate) async fn download(
        &self,
        path: &str,
        target: &Path,
        limit: u64,
    ) -> Result<Option<String>> {
        for id in self.ids(path).await? {
            let response = self.content(&id).await?;
            if response.status() != StatusCode::NOT_FOUND {
                return save_hashed(response, target, limit, PLACE, google::unreachable)
                    .await
                    .map(Some);
            }
        }
        self.forget(path);
        Ok(None)
    }

    pub(crate) async fn list(&self, path: &str) -> Result<Vec<String>> {
        let Some(parent) = self.folder(path).await? else {
            return Ok(Vec::new());
        };
        let entries = self.children(&parent, None).await?;
        if entries.is_empty() {
            self.check_root().await?;
            if path != ROOT && !self.alive(&parent).await? {
                self.folders
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(path);
            }
        }
        let mut names: HashMap<String, Vec<String>> = HashMap::new();
        for entry in entries {
            names.entry(entry.name).or_default().push(entry.id);
        }
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        files.retain(|known, _| split(known).0 != path);
        files.extend(
            names
                .iter()
                .map(|(name, ids)| (format!("{path}{name}"), ids.clone())),
        );
        Ok(names.into_keys().collect())
    }

    /// Deletes every file at `path`, without Drive's trash: GoonCave keeps its own.
    pub(crate) async fn delete(&self, path: &str) -> Result<()> {
        for entry in self.versions(path).await? {
            self.remove(&entry.id).await?;
        }
        self.forget(path);
        Ok(())
    }

    /// Deletes one file; one already gone is fine.
    async fn remove(&self, id: &str) -> Result<()> {
        self.send(|| self.file(Method::DELETE, id)).await.map(drop)
    }
}

#[cfg(test)]
pub(crate) mod tests;
