//! A small WebDAV client: whole-file reads and writes guarded by ETags, folder creation, listing
//! and deletion, enough for a sync folder.

use crate::{Error, Result};
use percent_encoding::percent_decode_str;
use reqwest::{header, Method, StatusCode, Url};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);
/// Originals can take longer than [`TIMEOUT`] in total; only a transfer that stops moving fails.
const STALL: Duration = Duration::from_secs(60);
/// A file larger than this is refused instead of filling memory.
const MAX_DOWNLOAD_BYTES: u64 = 512 << 20;
/// Tells Nextcloud to delete a file instead of moving it to its trash.
const SKIP_TRASH: (&str, &str) = ("X-NC-Skip-Trashbin", "true");

/// What a read of a file found.
pub(crate) enum Fetched {
    Missing,
    /// The file still has the ETag the read named.
    Unchanged,
    Found(Vec<u8>, Option<String>),
}

/// What a conditional write did.
pub(crate) enum Put {
    /// The condition no longer held; nothing was written.
    Stale,
    /// Written; the server's new ETag, when it sends one.
    Written(Option<String>),
}

/// When a write may replace what is in the folder.
pub(crate) enum Condition<'a> {
    /// Only while no file exists at the path.
    Absent,
    /// Only while the file still has this ETag.
    Matches(&'a str),
    /// Always.
    Any,
}

/// What moving an upload over the file did.
#[cfg_attr(test, derive(Debug, PartialEq))]
enum Replaced {
    Done,
    Stale,
    /// The server has no usable MOVE.
    Unsupported,
}

/// What a MOVE's answer says happened, or `None` for a refusal.
fn moved(status: StatusCode) -> Option<Replaced> {
    match status {
        StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT => Some(Replaced::Done),
        StatusCode::PRECONDITION_FAILED => Some(Replaced::Stale),
        // Apache behind an HTTPS proxy answers 502: it takes the `https` destination for
        // another server.
        StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED | StatusCode::BAD_GATEWAY => {
            eprintln!("[developer] The WebDAV folder answered {status} to MOVE, so the file is written in place");
            Some(Replaced::Unsupported)
        }
        _ => None,
    }
}

/// The whole body, refused past `MAX_DOWNLOAD_BYTES` whether or not the server announced its size.
async fn read_capped(mut response: reqwest::Response, url: &Url) -> Result<Vec<u8>> {
    let too_large = || {
        Error::Remote(format!(
            "A file in the WebDAV folder is larger than {} MB, too large for GoonCave to read.",
            MAX_DOWNLOAD_BYTES >> 20
        ))
    };
    let expected = response.content_length();
    if expected.is_some_and(|length| length > MAX_DOWNLOAD_BYTES) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| unreachable_folder(error, url))?
    {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > MAX_DOWNLOAD_BYTES {
            return Err(too_large());
        }
    }
    if let Some(expected) = expected.filter(|&n| n != body.len() as u64) {
        eprintln!(
            "[developer] The WebDAV folder announced {expected} bytes for a file and sent {}",
            body.len()
        );
    }
    Ok(body)
}

/// What the folder says about a file without sending it.
enum Head {
    Missing,
    /// The server did not give an ETag.
    Unknown,
    Tag(String),
}

impl Head {
    fn may_be(&self, etag: &str) -> bool {
        match self {
            Head::Missing => false,
            Head::Unknown => true,
            Head::Tag(_) => self.is(etag),
        }
    }

    fn is(&self, etag: &str) -> bool {
        matches!(self, Head::Tag(tag) if tag == etag)
    }
}

pub(crate) struct Folder {
    base: Url,
    username: String,
    password: String,
    client: reqwest::Client,
    transfers: reqwest::Client,
}

/// Turns a failed request into a message that names the cause, so the user knows what to fix.
fn unreachable_folder(error: reqwest::Error, url: &Url) -> Error {
    eprintln!("WebDAV request failed: {error:?}");
    let host = url.host_str().unwrap_or("the server");
    let mut causes = String::new();
    let mut source: Option<&dyn std::error::Error> = Some(&error);
    while let Some(cause) = source {
        causes.push_str(&cause.to_string().to_lowercase());
        causes.push('\n');
        source = cause.source();
    }
    let message = if causes.contains("dns error") || causes.contains("failed to lookup address") {
        format!("GoonCave cannot find the server {host}. Check the address. If it is a Tailscale or home network name, check that this device is connected to that network.")
    } else if causes.contains("certificate") {
        format!("The certificate of {host} is not valid for this address, so the connection is not secure. Use the address the server's certificate was issued for.")
    } else if error.is_timeout() {
        silent(host)
    } else if causes.contains("connection refused") {
        format!("{host} refused the connection. Check that the server is on and that the address and port are right.")
    } else if error.is_redirect() {
        format!("{host} redirected the request too many times. Check the folder address.")
    } else {
        "GoonCave cannot reach the WebDAV folder. Check the address and the network, then try again.".to_owned()
    };
    Error::Remote(message)
}

fn silent(host: &str) -> String {
    format!("{host} did not answer in time. Check that the server is on and reachable from this device.")
}

fn refused(status: StatusCode, url: &Url) -> Error {
    eprintln!("WebDAV answered {status} for {url}");
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Error::Remote(
            "The WebDAV folder refused the user name or password. Check them and connect again."
                .into(),
        ),
        StatusCode::NOT_FOUND | StatusCode::CONFLICT => Error::Remote(
            "The WebDAV folder was not found. Check its address and connect again.".into(),
        ),
        StatusCode::INSUFFICIENT_STORAGE => {
            Error::Remote("The WebDAV folder is full. Free some space, then sync again.".into())
        }
        _ => Error::Remote("The WebDAV folder answered with an error. Try again later.".into()),
    }
}

impl Folder {
    /// `address` is the folder's `http` or `https` URL; GoonCave keeps its files below it.
    pub(crate) fn new(address: &str, username: &str, password: &str) -> Result<Self> {
        let invalid =
            || Error::Invalid("Enter the folder's full address, starting with https://.".into());
        let mut base = Url::parse(address.trim()).map_err(|_| invalid())?;
        match (base.scheme(), base.host_str()) {
            ("https", Some(_)) => {}
            ("http", Some(host)) if on_this_network(host) => {}
            ("http", Some(_)) => {
                return Err(Error::Invalid(
                    "Use an address starting with https://. Plain http:// would send your password unencrypted over the internet; it works only for folders on this computer or your home network."
                        .into(),
                ))
            }
            _ => return Err(invalid()),
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err(Error::Invalid(
                "Put the user name and password in their own fields, not in the folder address."
                    .into(),
            ));
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(|error| Error::Storage(error.to_string()))?;
        let transfers = reqwest::Client::builder()
            .connect_timeout(STALL)
            .read_timeout(STALL)
            .build()
            .map_err(|error| Error::Storage(error.to_string()))?;
        Ok(Self {
            base,
            username: username.to_owned(),
            password: password.to_owned(),
            client,
            transfers,
        })
    }

    fn url(&self, path: &str) -> Result<Url> {
        self.base
            .join(path)
            .map_err(|error| Error::Storage(format!("invalid WebDAV path {path}: {error}")))
    }

    fn request(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        self.authorized(self.client.request(method, url))
    }

    fn authorized(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.username.is_empty() && self.password.is_empty() {
            request
        } else {
            request.basic_auth(&self.username, Some(&self.password))
        }
    }

    /// The file, unless it still has the ETag `known`.
    pub(crate) async fn get(&self, path: &str, known: Option<&str>) -> Result<Fetched> {
        let url = self.url(path)?;
        let mut request = self.request(Method::GET, url.clone());
        if let Some(etag) = known {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        let response = request
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(Fetched::Missing);
        }
        if known.is_some() && response.status() == StatusCode::NOT_MODIFIED {
            return Ok(Fetched::Unchanged);
        }
        if !response.status().is_success() {
            return Err(refused(response.status(), &url));
        }
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = read_capped(response, &url).await?;
        Ok(Fetched::Found(body, etag))
    }

    /// Writes the file while `condition` holds. The body first goes to `temporary`, a path
    /// nothing has used yet, and replaces the file once it has all arrived: Nextcloud writes
    /// straight over an existing file, so an upload cut halfway would leave half of it there.
    /// A failure can leave `temporary` in the folder. A server without MOVE gets the file
    /// written in place.
    pub(crate) async fn put(
        &self,
        path: &str,
        temporary: String,
        body: Vec<u8>,
        condition: Condition<'_>,
    ) -> Result<Put> {
        let uploaded = match self
            .write(&temporary, body.clone(), &Condition::Absent)
            .await?
        {
            Put::Written(etag) => etag,
            Put::Stale => {
                return Err(Error::Remote(
                    "The WebDAV folder already has a file with a new upload's name. Try again."
                        .into(),
                ))
            }
        };
        let put = match self.replace(path, &temporary, &condition).await? {
            Replaced::Done => {
                // Another device may have written since: only this upload's own ETag says that
                // the folder holds what this device sent. Without it the next read is whole.
                let current = self.head(path).await.unwrap_or(Head::Unknown);
                return Ok(Put::Written(uploaded.filter(|etag| current.is(etag))));
            }
            Replaced::Stale => Put::Stale,
            Replaced::Unsupported => self.write(path, body, &condition).await?,
        };
        if let Err(error) = self.discard(&temporary).await {
            eprintln!("[developer] Cannot delete an unfinished upload: {error}");
        }
        Ok(put)
    }

    /// Moves `temporary` over `path` while `condition` holds.
    async fn replace(
        &self,
        path: &str,
        temporary: &str,
        condition: &Condition<'_>,
    ) -> Result<Replaced> {
        let url = self.url(temporary)?;
        let target = self.url(path)?;
        let request = || {
            self.request(
                Method::from_bytes(b"MOVE").expect("valid method"),
                url.clone(),
            )
            .header("Destination", target.as_str())
            .header(
                "Overwrite",
                if matches!(condition, Condition::Absent) {
                    "F"
                } else {
                    "T"
                },
            )
            // Nextcloud deletes the file it replaces; each upload would fill its trash.
            .header(SKIP_TRASH.0, SKIP_TRASH.1)
        };
        let mut moving = request();
        if let Condition::Matches(etag) = condition {
            // Some servers ignore `If`: this check leaves them only the moment before the MOVE.
            if !self.head(path).await?.may_be(etag) {
                return Ok(Replaced::Stale);
            }
            // `If-Match` would name the moved file; only `If` can name the one it replaces.
            moving = moving.header("If", format!("<{target}> ([{etag}])"));
        }
        let send = |request: reqwest::RequestBuilder| async {
            let response = request
                .send()
                .await
                .map_err(|error| unreachable_folder(error, &url))?;
            Ok::<_, Error>(response.status())
        };
        let mut status = send(moving).await?;
        if let Condition::Matches(etag) = condition {
            // Some servers know only lock tokens and refuse every ETag in `If`. Without an ETag
            // here, the refusal may mean another device wrote the file.
            if status == StatusCode::PRECONDITION_FAILED && self.head(path).await?.is(etag) {
                status = send(request()).await?;
            }
        }
        moved(status).ok_or_else(|| refused(status, &url))
    }

    async fn head(&self, path: &str) -> Result<Head> {
        let url = self.url(path)?;
        let response = self
            .request(Method::HEAD, url.clone())
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(Head::Missing);
        }
        Ok(response
            .headers()
            .get(header::ETAG)
            .filter(|_| response.status().is_success())
            .and_then(|value| value.to_str().ok())
            .map_or(Head::Unknown, |etag| Head::Tag(etag.to_owned())))
    }

    async fn write(&self, path: &str, body: Vec<u8>, condition: &Condition<'_>) -> Result<Put> {
        let url = self.url(path)?;
        let request = match condition {
            Condition::Absent => self
                .request(Method::PUT, url.clone())
                .header(header::IF_NONE_MATCH, "*"),
            Condition::Matches(etag) => self
                .request(Method::PUT, url.clone())
                .header(header::IF_MATCH, *etag),
            Condition::Any => self.request(Method::PUT, url.clone()),
        };
        let response = request
            .body(body)
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        match response.status() {
            status if status.is_success() => Ok(Put::Written(
                response
                    .headers()
                    .get(header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
            )),
            StatusCode::PRECONDITION_FAILED => Ok(Put::Stale),
            status => Err(refused(status, &url)),
        }
    }

    /// Uploads the file at `local` unless the folder already has `path`. Streams from disk.
    pub(crate) async fn put_file(&self, path: &str, local: &std::path::Path) -> Result<()> {
        self.put_moving(path, local, STALL).await
    }

    /// Sends `local` for as long as it keeps moving. reqwest's read timeout counts from the start
    /// of the request, so it would cut every upload that takes longer than it.
    async fn put_moving(&self, path: &str, local: &std::path::Path, stall: Duration) -> Result<()> {
        use std::sync::{Arc, Mutex, PoisonError};
        use tokio::{io::AsyncReadExt, time::Instant};
        let url = self.url(path)?;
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
        let request = self
            .authorized(self.client.put(url.clone()))
            .timeout(Duration::MAX)
            .header(header::IF_NONE_MATCH, "*")
            .header(header::CONTENT_LENGTH, length)
            .body(reqwest::Body::wrap_stream(pieces))
            .send();
        tokio::pin!(request);
        let response = loop {
            let last = *moved.lock().unwrap_or_else(PoisonError::into_inner);
            tokio::select! {
                response = &mut request => {
                    break response.map_err(|error| unreachable_folder(error, &url))?;
                }
                () = tokio::time::sleep_until(last + stall) => {}
            }
            if *moved.lock().unwrap_or_else(PoisonError::into_inner) == last {
                eprintln!("WebDAV upload stopped moving: {url}");
                return Err(Error::Remote(silent(
                    url.host_str().unwrap_or("the server"),
                )));
            }
        };
        match response.status() {
            status if status.is_success() || status == StatusCode::PRECONDITION_FAILED => Ok(()),
            status => Err(refused(status, &url)),
        }
    }

    /// The address of `path` and the headers to send with a GET of it, for a download the system
    /// makes while the app is suspended.
    pub(crate) fn download_request(&self, path: &str) -> Result<(String, Vec<(String, String)>)> {
        let url = self.url(path)?;
        let request = self
            .authorized(self.transfers.get(url.clone()))
            .build()
            .map_err(|error| Error::Storage(error.to_string()))?;
        let headers = request
            .headers()
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        Ok((url.into(), headers))
    }

    /// Streams the file at `path` into `target` and returns its SHA-256, or `None` when the
    /// folder has no such file. Refuses more than `limit` bytes.
    pub(crate) async fn download(
        &self,
        path: &str,
        target: &std::path::Path,
        limit: u64,
    ) -> Result<Option<String>> {
        use sha2::{Digest, Sha256};
        use tokio::io::AsyncWriteExt;
        let url = self.url(path)?;
        let mut response = self
            .authorized(self.transfers.get(url.clone()))
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(refused(response.status(), &url));
        }
        let too_large =
            || Error::Remote("A file in the WebDAV folder is larger than expected.".into());
        let mut file = tokio::fs::File::create(target).await?;
        let (mut hasher, mut size) = (Sha256::new(), 0u64);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| unreachable_folder(error, &url))?
        {
            size += chunk.len() as u64;
            if size > limit {
                return Err(too_large());
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;
        Ok(Some(
            hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ))
    }

    /// Creates the folder at `path` (ending in `/`) unless it exists.
    pub(crate) async fn create_folder(&self, path: &str) -> Result<()> {
        let url = self.url(path)?;
        let response = self
            .request(
                Method::from_bytes(b"MKCOL").expect("valid method"),
                url.clone(),
            )
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        match response.status() {
            status if status.is_success() => Ok(()),
            // An existing folder answers 405; some servers say so with 409 or 301.
            StatusCode::METHOD_NOT_ALLOWED
            | StatusCode::MOVED_PERMANENTLY
            | StatusCode::CONFLICT
                if self.exists(path).await? =>
            {
                Ok(())
            }
            status => Err(refused(status, &url)),
        }
    }

    async fn propfind(&self, path: &str) -> Result<Option<String>> {
        let url = self.url(path)?;
        let response = self
            .request(Method::from_bytes(b"PROPFIND").expect("valid method"), url.clone())
            .header("Depth", "1")
            .header(header::CONTENT_TYPE, "application/xml")
            .body(r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#)
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(refused(response.status(), &url));
        }
        Ok(Some(
            response
                .text()
                .await
                .map_err(|error| unreachable_folder(error, &url))?,
        ))
    }

    async fn exists(&self, path: &str) -> Result<bool> {
        Ok(self.propfind(path).await?.is_some())
    }

    /// Names of the entries directly inside the folder at `path` (ending in `/`).
    pub(crate) async fn list(&self, path: &str) -> Result<Vec<String>> {
        let Some(xml) = self.propfind(path).await? else {
            return Ok(Vec::new());
        };
        let folder = self.url(path)?;
        // A server may escape characters the typed address has bare, such as `@`.
        let decoded = |path: &str| percent_decode_str(path).decode_utf8_lossy().into_owned();
        let root = decoded(folder.path());
        let mut names = Vec::new();
        for href in hrefs(&xml)? {
            let Ok(entry) = folder.join(&href) else {
                continue;
            };
            // The name stays as the server wrote it: callers put it back into an address.
            let Some((parent, name)) = entry.path().trim_end_matches('/').rsplit_once('/') else {
                continue;
            };
            if !name.is_empty() && decoded(parent) + "/" == root {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }

    pub(crate) async fn delete(&self, path: &str) -> Result<()> {
        let url = self.url(path)?;
        self.remove(self.request(Method::DELETE, url.clone()), url)
            .await
    }

    /// Deletes an unfinished upload without keeping it in Nextcloud's trash.
    pub(crate) async fn discard(&self, path: &str) -> Result<()> {
        let url = self.url(path)?;
        let request = self
            .request(Method::DELETE, url.clone())
            .header(SKIP_TRASH.0, SKIP_TRASH.1);
        self.remove(request, url).await
    }

    async fn remove(&self, request: reqwest::RequestBuilder, url: Url) -> Result<()> {
        let response = request
            .send()
            .await
            .map_err(|error| unreachable_folder(error, &url))?;
        match response.status() {
            status if status.is_success() || status == StatusCode::NOT_FOUND => Ok(()),
            status => Err(refused(status, &url)),
        }
    }
}

/// Loopback and private-range hosts, where plain `http` does not cross the internet.
fn on_this_network(host: &str) -> bool {
    use std::net::IpAddr;
    match host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    }
}

/// The `href` values of a PROPFIND answer, whatever prefix the server gives the `DAV:` namespace.
fn hrefs(xml: &str) -> Result<Vec<String>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let (mut href, mut found) = (None::<String>, Vec::new());
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag)) if tag.local_name().as_ref() == "href" => {
                href = Some(String::new());
            }
            Ok(Event::End(tag)) if tag.local_name().as_ref() == "href" => {
                found.extend(href.take().map(|href| href.trim().to_owned()));
            }
            Ok(Event::Text(text)) => {
                if let Some(href) = &mut href {
                    href.push_str(&text.xml10_content());
                }
            }
            // `&amp;` and the like split the text around them.
            Ok(Event::GeneralRef(entity)) => {
                if let Some(href) = &mut href {
                    let raw = format!("&{};", &*entity);
                    href.push_str(
                        &quick_xml::escape::unescape(&raw).unwrap_or(raw.as_str().into()),
                    );
                }
            }
            Ok(Event::Eof) => return Ok(found),
            Err(error) => {
                eprintln!("Invalid WebDAV listing: {error}");
                return Err(Error::Remote(
                    "The WebDAV folder sent a listing GoonCave cannot read.".into(),
                ));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_answer_says_whether_the_file_was_replaced() {
        for (status, expected) in [
            (StatusCode::CREATED, Some(Replaced::Done)),
            (StatusCode::NO_CONTENT, Some(Replaced::Done)),
            (StatusCode::PRECONDITION_FAILED, Some(Replaced::Stale)),
            (StatusCode::METHOD_NOT_ALLOWED, Some(Replaced::Unsupported)),
            (StatusCode::BAD_GATEWAY, Some(Replaced::Unsupported)),
            (StatusCode::FORBIDDEN, None),
        ] {
            assert_eq!(moved(status), expected, "{status}");
        }
    }

    #[test]
    fn a_background_download_carries_the_folders_login() {
        let folder = Folder::new("https://dav.example.com/files", "ann", "secret").unwrap();
        let (url, headers) = folder.download_request("GoonCave/media/a.png").unwrap();
        assert_eq!(url, "https://dav.example.com/files/GoonCave/media/a.png");
        assert_eq!(
            headers,
            [(
                "authorization".to_owned(),
                "Basic YW5uOnNlY3JldA==".to_owned()
            )]
        );
        let open = Folder::new("https://dav.example.com/files", "", "").unwrap();
        assert!(open.download_request("a").unwrap().1.is_empty());
    }

    #[test]
    fn listings_with_any_namespace_prefix_give_their_hrefs() {
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
            <D:response><D:href>/dav/GoonCave/backups/</D:href></D:response>
            <D:response><D:href>/dav/GoonCave/backups/2026-10-01.json.gz</D:href></D:response>
            </D:multistatus>"#;
        assert_eq!(
            hrefs(xml).unwrap(),
            [
                "/dav/GoonCave/backups/",
                "/dav/GoonCave/backups/2026-10-01.json.gz"
            ]
        );
    }

    #[test]
    fn an_address_with_an_escaped_character_stays_whole() {
        let xml = r#"<d:href xmlns:d="DAV:">/dav/R&amp;D&#x40;home/GoonCave/</d:href>"#;
        assert_eq!(hrefs(xml).unwrap(), ["/dav/R&D@home/GoonCave/"]);
    }

    #[tokio::test]
    async fn a_listing_matches_an_address_the_server_escapes() {
        let app = axum::Router::new().fallback(|| async {
            r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/me%40home/GoonCave/</d:href></d:response>
               <d:response><d:href>/dav/me%40home/GoonCave/a%23.png</d:href></d:response></d:multistatus>"#
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/dav/me@home", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let folder = Folder::new(&address, "", "").unwrap();
        assert_eq!(folder.list("GoonCave/").await.unwrap(), ["a%23.png"]);
    }

    /// A folder that reads 20 MB of an upload per second, and one that reads nothing when `stuck`.
    async fn slow_folder(stuck: bool) -> Folder {
        let app = axum::Router::new().fallback(move |body: axum::body::Body| async move {
            use futures_util::StreamExt;
            if stuck {
                std::future::pending::<()>().await;
            }
            let mut pieces = body.into_data_stream();
            while let Some(piece) = pieces.next().await {
                let bytes = piece.unwrap().len() as u64;
                tokio::time::sleep(Duration::from_nanos(bytes * 50)).await;
            }
            StatusCode::CREATED
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Folder::new(&address, "", "").unwrap()
    }

    #[tokio::test]
    async fn only_an_upload_that_stops_moving_is_cut() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(80_000_000).unwrap();
        let stall = Duration::from_secs(2);

        slow_folder(false)
            .await
            .put_moving("x", file.path(), stall)
            .await
            .unwrap();

        let error = slow_folder(true)
            .await
            .put_moving("x", file.path(), stall)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("did not answer in time"));
    }

    async fn failure(address: &str) -> String {
        Folder::new(address, "", "")
            .unwrap()
            .get("x", None)
            .await
            .err()
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn a_file_announced_past_the_cap_is_refused_before_it_is_read() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                MAX_DOWNLOAD_BYTES + 1
            );
            let _ = socket.write_all(head.as_bytes()).await;
        });
        let folder = Folder::new(&format!("http://{address}/dav"), "ann", "secret").unwrap();
        let error = match folder.get("a.json", None).await {
            Err(error) => error.to_string(),
            Ok(_) => panic!("a file past the cap was read"),
        };
        assert!(error.contains("too large for GoonCave to read"), "{error}");
    }

    #[tokio::test]
    async fn unreachable_folders_name_the_cause() {
        let unknown = failure("https://nowhere.invalid/dav").await;
        assert!(
            unknown.contains("cannot find the server nowhere.invalid"),
            "{unknown}"
        );
        let refused = failure("http://127.0.0.1:1/dav").await;
        assert!(
            refused.contains("127.0.0.1 refused the connection"),
            "{refused}"
        );
    }

    #[test]
    fn addresses_must_be_web_urls() {
        assert!(Folder::new("ftp://example.org/x", "", "").is_err());
        assert!(Folder::new("not a url", "", "").is_err());
        assert!(Folder::new("http://example.org/dav", "", "").is_err());
        assert!(Folder::new("http://8.8.8.8/dav", "", "").is_err());
        assert!(Folder::new("https://me:secret@example.org/dav", "", "").is_err());
        for local in [
            "http://localhost:8080/dav",
            "http://127.0.0.1/dav",
            "http://192.168.1.6/dav",
            "http://[::1]/dav",
        ] {
            assert!(Folder::new(local, "", "").is_ok(), "{local}");
        }
        let folder = Folder::new("https://example.org/dav", "", "").unwrap();
        assert_eq!(
            folder.url("GoonCave/library.json.gz").unwrap().as_str(),
            "https://example.org/dav/GoonCave/library.json.gz"
        );
    }
}
