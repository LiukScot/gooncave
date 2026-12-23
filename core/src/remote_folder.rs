//! The folder devices sync through: a WebDAV folder or Google Drive. Sync and originals use it
//! through [`Folder`] and never ask which one it is.

use crate::{drive::Drive, webdav, Error, Result};
use std::{path::Path, sync::Arc, time::Duration};

/// Originals have no limit in total; only a transfer that stops moving this long fails.
pub(crate) const STALL: Duration = Duration::from_secs(60);
/// A file larger than this is refused instead of filling memory.
pub(crate) const MAX_DOWNLOAD_BYTES: u64 = 512 << 20;

/// What a read of a file found.
pub(crate) enum Fetched {
    Missing,
    /// The file still has the ETag the read named.
    Unchanged,
    /// Every version stored under the path, and their ETag. WebDAV has one; Google Drive has
    /// several when devices uploaded at the same moment, and all of them must be merged.
    Found(Vec<Vec<u8>>, Option<String>),
}

/// What a conditional write did.
pub(crate) enum Put {
    /// The condition no longer held; nothing was written.
    Stale,
    /// Written; the new ETag, when the folder gives one.
    Written(Option<String>),
}

/// When a write may replace what is in the folder. Google Drive cannot refuse a write: there the
/// condition names the versions the write replaces, and any other version stays beside it.
pub(crate) enum Condition<'a> {
    /// Only while no file exists at the path.
    Absent,
    /// Only while the file still has this ETag.
    Matches(&'a str),
    /// Always.
    Any,
}

pub(crate) enum Folder {
    Webdav(webdav::Folder),
    Drive(Arc<Drive>),
}

impl Folder {
    /// See [`webdav::Folder::new`].
    pub(crate) fn webdav(address: &str, username: &str, password: &str) -> Result<Self> {
        webdav::Folder::new(address, username, password).map(Self::Webdav)
    }

    /// The file, unless it still has the ETag `known`.
    pub(crate) async fn get(&self, path: &str, known: Option<&str>) -> Result<Fetched> {
        match self {
            Self::Webdav(folder) => folder.get(path, known).await,
            Self::Drive(drive) => drive.get(path, known).await,
        }
    }

    /// Writes the file while `condition` holds. A cut upload never damages what is at `path`;
    /// a WebDAV folder uploads to `temporary` for that, a path nothing has used yet.
    pub(crate) async fn put(
        &self,
        path: &str,
        temporary: String,
        body: Vec<u8>,
        condition: Condition<'_>,
    ) -> Result<Put> {
        match self {
            Self::Webdav(folder) => folder.put(path, temporary, body, condition).await,
            Self::Drive(drive) => drive.put(path, body, condition).await,
        }
    }

    /// Uploads the file at `local` unless the folder already has `path`. Streams from disk.
    pub(crate) async fn put_file(&self, path: &str, local: &Path) -> Result<()> {
        match self {
            Self::Webdav(folder) => folder.put_file(path, local).await,
            Self::Drive(drive) => drive.put_file(path, local).await,
        }
    }

    /// The address of `path` and the headers to send with a GET of it, for a download the system
    /// makes while the app is suspended. Google Drive's headers work for about an hour.
    pub(crate) async fn download_request(
        &self,
        path: &str,
    ) -> Result<(String, Vec<(String, String)>)> {
        match self {
            Self::Webdav(folder) => folder.download_request(path),
            Self::Drive(drive) => drive.download_request(path).await,
        }
    }

    /// Streams the file at `path` into `target` and returns its SHA-256, or `None` when the
    /// folder has no such file. Refuses more than `limit` bytes.
    pub(crate) async fn download(
        &self,
        path: &str,
        target: &Path,
        limit: u64,
    ) -> Result<Option<String>> {
        match self {
            Self::Webdav(folder) => folder.download(path, target, limit).await,
            Self::Drive(drive) => drive.download(path, target, limit).await,
        }
    }

    /// Creates the folder at `path` (ending in `/`) unless it exists.
    pub(crate) async fn create_folder(&self, path: &str) -> Result<()> {
        match self {
            Self::Webdav(folder) => folder.create_folder(path).await,
            Self::Drive(drive) => drive.create_folder(path).await,
        }
    }

    /// Names of the files directly inside the folder at `path` (ending in `/`).
    pub(crate) async fn list(&self, path: &str) -> Result<Vec<String>> {
        match self {
            Self::Webdav(folder) => folder.list(path).await,
            Self::Drive(drive) => drive.list(path).await,
        }
    }

    pub(crate) async fn delete(&self, path: &str) -> Result<()> {
        match self {
            Self::Webdav(folder) => folder.delete(path).await,
            Self::Drive(drive) => drive.delete(path).await,
        }
    }

    /// Deletes an unfinished upload without keeping it in Nextcloud's trash.
    pub(crate) async fn discard(&self, path: &str) -> Result<()> {
        match self {
            Self::Webdav(folder) => folder.discard(path).await,
            Self::Drive(drive) => drive.delete(path).await,
        }
    }
}

/// The whole body, refused past [`MAX_DOWNLOAD_BYTES`] whether or not the server announced its
/// size. `place` names the folder in messages; `lost` explains a broken connection.
pub(crate) async fn read_capped(
    mut response: reqwest::Response,
    place: &str,
    lost: impl Fn(reqwest::Error) -> Error,
) -> Result<Vec<u8>> {
    let too_large = || {
        Error::Remote(format!(
            "A file in {place} is larger than {} MB, too large for GoonCave to read.",
            MAX_DOWNLOAD_BYTES >> 20
        ))
    };
    let expected = response.content_length();
    if expected.is_some_and(|length| length > MAX_DOWNLOAD_BYTES) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(&lost)? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > MAX_DOWNLOAD_BYTES {
            return Err(too_large());
        }
    }
    if let Some(expected) = expected.filter(|&n| n != body.len() as u64) {
        eprintln!(
            "[developer] {place} announced {expected} bytes for a file and sent {}",
            body.len()
        );
    }
    Ok(body)
}

/// Streams the body into `target` and returns its SHA-256. Refuses more than `limit` bytes.
pub(crate) async fn save_hashed(
    mut response: reqwest::Response,
    target: &Path,
    limit: u64,
    place: &str,
    lost: impl Fn(reqwest::Error) -> Error,
) -> Result<String> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let mut file = tokio::fs::File::create(target).await?;
    let (mut hasher, mut size) = (Sha256::new(), 0u64);
    while let Some(chunk) = response.chunk().await.map_err(&lost)? {
        size += chunk.len() as u64;
        if size > limit {
            return Err(Error::Remote(format!(
                "A file in {place} is larger than expected."
            )));
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.sync_all().await?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Sends the file at `local` as the body of `request` for as long as it keeps moving. reqwest's
/// read timeout counts from the start of the request, so it would cut every upload that takes
/// longer than it.
pub(crate) async fn send_moving(
    request: reqwest::RequestBuilder,
    local: &Path,
    stall: Duration,
    stalled: impl Fn() -> Error,
    lost: impl Fn(reqwest::Error) -> Error,
) -> Result<reqwest::Response> {
    use std::sync::{Mutex, PoisonError};
    use tokio::{io::AsyncReadExt, time::Instant};
    let file = tokio::fs::File::open(local).await?;
    let length = file.metadata().await?.len();
    let moved = Arc::new(Mutex::new(Instant::now()));
    let sent = moved.clone();
    // The connection asks for the next piece when it has room for it.
    let pieces = futures_util::stream::try_unfold(file, move |mut file| {
        *sent.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        async move {
            let mut piece = vec![0; 64 * 1024];
            let read = file.read(&mut piece).await?;
            piece.truncate(read);
            std::io::Result::Ok((read > 0).then_some((piece, file)))
        }
    });
    let request = request
        .timeout(Duration::MAX)
        .header(reqwest::header::CONTENT_LENGTH, length)
        .body(reqwest::Body::wrap_stream(pieces))
        .send();
    tokio::pin!(request);
    loop {
        let last = *moved.lock().unwrap_or_else(PoisonError::into_inner);
        tokio::select! {
            response = &mut request => return response.map_err(lost),
            () = tokio::time::sleep_until(last + stall) => {}
        }
        if *moved.lock().unwrap_or_else(PoisonError::into_inner) == last {
            return Err(stalled());
        }
    }
}
