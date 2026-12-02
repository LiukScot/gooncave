use crate::{Error, Result};
use reqwest::{
    header::{HeaderMap, LOCATION},
    Client, Url,
};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, SemaphorePermit};

pub(crate) const MAX_API_BYTES: usize = 8 * 1024 * 1024;
const NETWORK_CONCURRENCY: usize = 4;
pub(crate) const USER_AGENT: &str = "GoonCave (https://github.com/LiukScot/gooncave)";
/// How long a request may take, its answer included, and how long one may go without data.
const TIMEOUT: Duration = Duration::from_secs(25);
/// How long the download of a whole file may take. It ends much sooner when its data stops, so
/// this only ends one from a site that keeps sending almost nothing.
const LONGEST_DOWNLOAD: Duration = Duration::from_secs(6 * 60 * 60);
/// Seconds between attempts after a CAPTCHA or a 429; its length is the retry
/// count. Cloudflare challenges only some requests, so a later one often passes.
#[cfg(not(test))]
const RETRY_DELAYS: &[u64] = &[2, 5, 12];
#[cfg(test)]
const RETRY_DELAYS: &[u64] = &[0, 0, 0];
static SLOTS: OnceLock<Semaphore> = OnceLock::new();
/// A client per host keeps its connections open; a new one costs a TLS handshake per request.
/// Each pins the addresses checked when it was built, so it expires to follow DNS changes.
static CLIENTS: OnceLock<std::sync::Mutex<HashMap<String, (Instant, Client)>>> = OnceLock::new();
const CLIENT_LIFETIME: Duration = Duration::from_secs(5 * 60);
const MAX_CLIENTS: usize = 64;
static PAGE_REQUEST: OnceLock<tokio::sync::Mutex<tokio::time::Instant>> = OnceLock::new();
/// A site that answered 429 is asked nothing for this long, doubled for each 429 in a row.
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(5 * 60);
/// A site's pause after a 429.
struct Pause {
    since: Instant,
    until: Instant,
    /// Its 429s in a row.
    strikes: u32,
}
/// Sites pausing after a 429, by host and port.
static LIMITED: std::sync::Mutex<Option<HashMap<String, Pause>>> = std::sync::Mutex::new(None);

fn site_key(target: &Url) -> String {
    format!(
        "{}:{}",
        target.host_str().unwrap_or_default(),
        target.port_or_known_default().unwrap_or_default()
    )
}

fn rate_limited() -> Error {
    Error::Refused {
        code: "BOORU_RATE_LIMITED",
        message: "The site is limiting requests. Wait a moment and try again.".into(),
    }
}

/// How long a site is left alone after its `strikes`-th 429 in a row; `asked` is its Retry-After.
fn pause_after(strikes: u32, asked: Option<Duration>) -> Duration {
    FIRST_PAUSE
        .saturating_mul(1 << strikes.saturating_sub(1).min(16))
        .max(asked.unwrap_or_default())
        .min(LONGEST_PAUSE)
}

/// The error for a site still pausing after a 429. Every part of the app asks the sites on its
/// own, so without this each one keeps sending requests the site only answers with another 429.
fn pausing(target: &Url) -> Option<Error> {
    let sites = LIMITED.lock().unwrap_or_else(|p| p.into_inner());
    let pause = sites.as_ref()?.get(&site_key(target))?;
    (Instant::now() < pause.until).then(rate_limited)
}

/// Records a site's answer to a request `sent` then: a 429 starts or lengthens its pause, a
/// success ends it. A success sent before the pause began says nothing about the limit.
fn note(target: &Url, status: u16, asked: Option<Duration>, sent: Instant) {
    let mut sites = LIMITED.lock().unwrap_or_else(|p| p.into_inner());
    let sites = sites.get_or_insert_with(HashMap::new);
    let key = site_key(target);
    if status == 429 {
        // A request sent before the pause began met the same limit: it is not another strike.
        if let Some(pause) = sites.get_mut(&key).filter(|pause| sent < pause.since) {
            pause.until = pause
                .until
                .max(Instant::now() + pause_after(pause.strikes, asked));
            return;
        }
        let strikes = sites.get(&key).map_or(0, |pause| pause.strikes) + 1;
        let pause = pause_after(strikes, asked);
        eprintln!(
            "[developer] {} is limiting requests (429, {strikes} in a row); GoonCave asks it nothing for {} seconds.",
            target.host_str().unwrap_or_default(),
            pause.as_secs()
        );
        let since = Instant::now();
        let until = since + pause;
        sites.insert(
            key,
            Pause {
                since,
                until,
                strikes,
            },
        );
    } else if (200..300).contains(&status)
        && sites.get(&key).is_some_and(|pause| sent >= pause.since)
    {
        sites.remove(&key);
    }
}

fn note_response(target: &Url, response: &reqwest::Response, sent: Instant) {
    let asked = response
        .headers()
        .get("retry-after")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<u64>().ok())
        .map(Duration::from_secs);
    note(target, response.status().as_u16(), asked, sent);
}

async fn pace(target: &Url) {
    // Only pages behind a browser check are paced; their thumbnail and file hosts are a CDN.
    if crate::browser::serves(target) {
        let mut next = PAGE_REQUEST
            .get_or_init(|| tokio::sync::Mutex::new(tokio::time::Instant::now()))
            .lock()
            .await;
        tokio::time::sleep_until(*next).await;
        *next = tokio::time::Instant::now() + Duration::from_secs(1);
    }
}

pub(crate) const CLOUDFLARE_CHALLENGE: &str = "The site answered with a Cloudflare browser check, which only a web browser can pass, so GoonCave could not check your credentials. Try again later; while the check stays on, use the site in your browser.";

pub(crate) fn remote(message: impl Into<String>) -> Error {
    Error::Remote(message.into())
}
pub(crate) fn captcha() -> Error {
    Error::Refused {
        code: "BOORU_CAPTCHA",
        message: CLOUDFLARE_CHALLENGE.into(),
    }
}
/// A Cloudflare challenge or a 429: both lift by themselves, so the client
/// may send the request again later.
fn paused(response: &reqwest::Response) -> Option<Error> {
    if response
        .headers()
        .get("cf-mitigated")
        .is_some_and(|v| v == "challenge")
    {
        return Some(captcha());
    }
    (response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS).then(rate_limited)
}
fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 0))
}
fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(ip) = ip.to_ipv4_mapped() {
        return public_v4(ip);
    }
    let s = ip.segments();
    // Only global unicast; exclude documentation and transition mechanisms embedding IPv4 targets.
    (s[0] & 0xe000) == 0x2000
        && s[0] != 0x2002
        && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
}
/// The variable that lets this run reach booru sites on this computer. Only the end-to-end tests
/// set it, to talk to a fake booru; otherwise a sync record could point a site at the device.
pub const LOCAL_SITES: &str = "GOONCAVE_TEST_LOCAL_SITES";

/// Whether [`LOCAL_SITES`] is `1` for this run.
pub fn local_sites_allowed() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| std::env::var_os(LOCAL_SITES).is_some_and(|value| value == "1"))
}

/// Sites on this computer are allowed for a whole process, so `test` runs itself again in one
/// that allows them. Returns whether this is that process.
#[cfg(test)]
pub(crate) fn allows_local_sites(test: &str) -> bool {
    if local_sites_allowed() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env(LOCAL_SITES, "1")
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("1 passed"),
        "{printed}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}
/// Whether two addresses share scheme, host and port, so a saved secret may go to both.
pub(crate) fn same_origin(a: &str, b: &str) -> bool {
    matches!((Url::parse(a), Url::parse(b)), (Ok(a), Ok(b)) if a.origin() == b.origin())
}
pub(crate) fn url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)
        .map_err(|_| Error::Invalid("Enter a complete HTTP or HTTPS site address.".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid(
            "Use an HTTP or HTTPS address without a password or fragment.".into(),
        ));
    }
    let host = url
        .host_str()
        .unwrap()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| !(public_ip(ip) || ip.is_loopback() && local_sites_allowed()))
    {
        return Err(Error::Invalid(
            "Choose a public booru address. Local and private addresses cannot be used.".into(),
        ));
    }
    Ok(url)
}

pub(crate) const NOT_FOUND: &str =
    "The post or API address was not found. Check the site address in Accounts.";
/// Whether the site answered that the requested post does not exist.
pub(crate) fn is_not_found(error: &Error) -> bool {
    matches!(error, Error::Remote(message) if message == NOT_FOUND)
}

pub(crate) const OFFLINE: &str = "The site is offline or under maintenance. Try again later.";

/// A site that failed, as the app lists it beside the results. `code` is `SITE_OFFLINE` when
/// the site is down, so the app does not send the person to check an account that is fine.
pub(crate) fn site_error(site_id: &str, site_name: &str, error: &str) -> serde_json::Value {
    let code = (error == OFFLINE).then_some("SITE_OFFLINE");
    serde_json::json!({"siteId": site_id, "siteName": site_name, "error": error, "code": code})
}

/// What a failed answer means for the person, by HTTP status.
fn status_message(status: u16) -> &'static str {
    match status {
        401 | 403 => "The site refused access. Check your API key or session in Accounts; it may also require a browser verification.",
        404 => NOT_FOUND,
        422 => "The site refused this search. Reduce the number of tags or change the search terms.",
        429 => "The site is limiting requests. Wait a moment and try again.",
        // Gateways and Cloudflare (520-530) answer these when the site behind them is down.
        502..=504 | 520..=530 => OFFLINE,
        500..=599 => "The site has a problem of its own and could not answer. Try again later.",
        _ => "The site could not complete the request. Try again later.",
    }
}

/// Whether a file host's `status` is its own answer, which a browser would get too: the file,
/// its absence, or a fault of the host. Any other may be Cloudflare refusing GoonCave.
fn answered_by_host(status: u16) -> bool {
    matches!(status, 200..=299 | 404 | 410 | 500..=599)
}

/// A write the site rejected: an outage (by status or by its page) or a rate limit says so, any
/// other status gets `refused`.
pub(crate) async fn rejected(response: reqwest::Response, refused: &str) -> Error {
    let status = response.status().as_u16();
    if offline_page(&error_page(response).await) {
        return remote(OFFLINE);
    }
    match status {
        429 | 500..=599 => remote(status_message(status)),
        _ => remote(refused),
    }
}

/// `Error::Refused` code for a FurAffinity user page that answers "This user cannot be found."
pub(crate) const USER_NOT_FOUND: &str = "FA_USER_NOT_FOUND";
const USER_NOT_FOUND_PAGE: &str = "This user cannot be found.";
const ERROR_PAGE_READ: usize = 64 * 1024;

/// The start of an error page, enough to read what it says.
async fn error_page(mut response: reqwest::Response) -> String {
    let mut body = Vec::new();
    while body.len() < ERROR_PAGE_READ {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            _ => break,
        }
    }
    String::from_utf8_lossy(&body).into_owned()
}

/// Whether a page's title says the site is down: FurAffinity answers its outages with 403 and
/// "FA is temporarily offline!", which by status alone reads as a refused account.
fn offline_page(page: &str) -> bool {
    let lower = page.to_ascii_lowercase();
    let title = lower
        .split_once("<title")
        .and_then(|(_, rest)| rest.split_once("</title>"))
        .map_or("", |(title, _)| title);
    title.contains("offline") || title.contains("maintenance")
}

/// The response when it succeeded; otherwise what its status, and for a refusal its page, means.
async fn checked(response: reqwest::Response) -> Result<reqwest::Response> {
    let status = response.status().as_u16();
    if response.status().is_success() {
        return Ok(response);
    }
    if !matches!(status, 400 | 401 | 403) {
        return Err(remote(status_message(status)));
    }
    let page = error_page(response).await;
    Err(if status == 400 && page.contains(USER_NOT_FOUND_PAGE) {
        Error::Refused {
            code: USER_NOT_FOUND,
            message: "FurAffinity does not know this user.".into(),
        }
    } else if offline_page(&page) {
        remote(OFFLINE)
    } else {
        remote(status_message(status))
    })
}

/// Fetches `target` through the registered browser engine when it serves that host.
async fn browse(target: &Url, headers: &HeaderMap) -> Result<Option<reqwest::Response>> {
    let Some(browser) = crate::browser::get().filter(|_| crate::browser::serves(target)) else {
        return Ok(None);
    };
    let cookie = headers
        .get(reqwest::header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    pace(target).await;
    if let Some(error) = pausing(target) {
        return Err(error);
    }
    let sent = Instant::now();
    let page = browser
        .fetch(target.to_string(), cookie)
        .await
        .map_err(remote)?;
    note(target, page.status, None, sent);
    let response = axum::http::Response::builder()
        .status(page.status)
        .body(page.body)
        .map_err(|_| remote("The site returned an invalid status."))?;
    Ok(Some(response.into()))
}

/// Fetches a media file of a checked site through the browser engine, when it can.
async fn browse_file(target: &Url) -> Result<Option<reqwest::Response>> {
    let Some(browser) =
        crate::browser::get().filter(|_| crate::browser::media_site(target).is_some())
    else {
        return Ok(None);
    };
    let Some(file) = browser
        .fetch_file(target.to_string())
        .await
        .map_err(remote)?
    else {
        return Ok(None);
    };
    Ok(Some(file_response(file.status, file.body)?))
}

/// The engine hands over bytes only; callers read the type from `Content-Type`, so it comes
/// from the bytes themselves.
fn file_response(status: u16, body: Vec<u8>) -> Result<reqwest::Response> {
    let mut response = axum::http::Response::builder().status(status);
    if let Some(kind) = infer::get(&body) {
        response = response.header(reqwest::header::CONTENT_TYPE, kind.mime_type());
    }
    let response = response
        .body(body)
        .map_err(|_| remote("The site returned an invalid status."))?;
    Ok(response.into())
}

#[derive(Clone, Default)]
pub(crate) struct Transport {
    #[cfg(test)]
    pub allow_loopback: bool,
}
impl Transport {
    fn loopback_allowed(&self) -> bool {
        #[cfg(test)]
        if self.allow_loopback {
            return true;
        }
        local_sites_allowed()
    }
    pub fn media_url(&self, raw: &str) -> Result<Url> {
        if self.loopback_allowed() {
            if let Ok(url) = Url::parse(raw) {
                if url.scheme() == "http"
                    && url.host_str() == Some("127.0.0.1")
                    && url.username().is_empty()
                    && url.password().is_none()
                {
                    return Ok(url);
                }
            }
        }
        url(raw)
    }
    pub async fn write(
        &self,
        target: Url,
        headers: HeaderMap,
        method: reqwest::Method,
        body: Option<String>,
    ) -> Result<reqwest::Response> {
        if let Some(error) = pausing(&target) {
            return Err(error);
        }
        if method == reqwest::Method::GET && body.is_none() {
            if let Some(response) = browse(&target, &headers).await? {
                return Ok(response);
            }
        }
        let client = self.client(&target).await?;
        let has_content_type = headers.contains_key(reqwest::header::CONTENT_TYPE);
        for attempt in 0.. {
            pace(&target).await;
            // The site may have started a pause while this request waited.
            if let Some(error) = pausing(&target) {
                return Err(error);
            }
            let mut request = client
                .request(method.clone(), target.clone())
                .headers(headers.clone());
            if let Some(body) = &body {
                if !has_content_type {
                    request = request.header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded",
                    );
                }
                request = request.body(body.clone());
            }
            // A lost response may follow a successful write; never repeat a mutation automatically.
            let sent = Instant::now();
            let response = request.send().await.map_err(|_| remote("The site's answer was interrupted. Check the post on the original site before retrying."))?;
            note_response(&target, &response, sent);
            // A CAPTCHA means the site did not run the write, so sending it again is safe. A 429
            // is not sent again here: the site is pausing (see `pausing`).
            let limited = response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS;
            match paused(&response) {
                Some(error) => match RETRY_DELAYS.get(attempt).filter(|_| !limited) {
                    Some(&delay) => tokio::time::sleep(Duration::from_secs(delay)).await,
                    None => return Err(error),
                },
                None => return Ok(response),
            }
        }
        unreachable!("the loop returns once the retries are spent")
    }
    pub(crate) async fn client(&self, url: &Url) -> Result<Client> {
        let host = url
            .host_str()
            .ok_or_else(|| remote("The site address has no host."))?;
        let port = url.port_or_known_default().unwrap_or(443);
        #[cfg(test)]
        let key = format!("{host}:{port}:{}", self.allow_loopback);
        #[cfg(not(test))]
        let key = format!("{host}:{port}");
        let clients = CLIENTS.get_or_init(Default::default);
        if let Some((built, client)) = clients.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
            if built.elapsed() < CLIENT_LIFETIME {
                return Ok(client.clone());
            }
        }
        let addrs: Vec<SocketAddr> = tokio::time::timeout(
            TIMEOUT,
            tokio::net::lookup_host((host.trim_matches(['[', ']']), port)),
        )
        .await
        .map_err(|_| {
            remote("The site's address lookup timed out. Check your connection and try again.")
        })?
        .map_err(|_| remote("The site could not be reached. Check your connection and try again."))?
        .collect();
        let allowed = |ip: IpAddr| public_ip(ip) || (ip.is_loopback() && self.loopback_allowed());
        if addrs.is_empty() || addrs.iter().any(|a| !allowed(a.ip())) {
            return Err(remote(
                "The site points to a local or private address. Choose a public booru.",
            ));
        }
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(TIMEOUT)
            .read_timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve_to_addrs(host, &addrs)
            .build()
            .map_err(|_| remote("The secure connection could not be initialized."))?;
        let mut clients = clients.lock().unwrap_or_else(|p| p.into_inner());
        clients.retain(|_, (built, _)| built.elapsed() < CLIENT_LIFETIME);
        if clients.len() >= MAX_CLIENTS {
            clients.clear();
        }
        clients.insert(key, (Instant::now(), client.clone()));
        Ok(client)
    }
    /// A file or response of any size: it goes on while its data keeps coming.
    pub async fn download(&self, target: Url, headers: HeaderMap) -> Result<reqwest::Response> {
        Ok(self
            .fetch(target, headers, false, LONGEST_DOWNLOAD)
            .await?
            .0)
    }
    /// [`Self::get`], taking at most `total`; with `limited`, each attempt also takes one of the shared network slots,
    /// returned with the response so it stays taken while the body downloads. A wait between
    /// attempts gives the slot back, or a site asking for a pause would stall every other one.
    async fn fetch(
        &self,
        mut target: Url,
        headers: HeaderMap,
        limited: bool,
        total: Duration,
    ) -> Result<(reqwest::Response, Option<SemaphorePermit<'static>>)> {
        if let Some(error) = pausing(&target) {
            return Err(error);
        }
        if let Some(response) = browse(&target, &headers).await? {
            return Ok((checked(response).await?, None));
        }
        // The engine fetches one file at a time from a hidden page, so a grid of thumbnails
        // queues for seconds; it is needed only while the host shows Cloudflare's check.
        if let Some(site) = crate::browser::get().and_then(|_| crate::browser::media_site(&target))
        {
            let client = self.client(&target).await?;
            let ask = || {
                client
                    .get(target.clone())
                    .headers(headers.clone())
                    .timeout(total)
                    .send()
            };
            let mut answer = ask().await;
            if let Ok(response) = &answer {
                if response.status().is_server_error() && paused(response).is_none() {
                    eprintln!(
                        "[developer] {}'s file host has a problem of its own ({}), so GoonCave asks it once more",
                        site.name,
                        response.status().as_u16()
                    );
                    tokio::time::sleep(Duration::from_secs(RETRY_DELAYS[0])).await;
                    answer = ask().await;
                }
            }
            match answer {
                Ok(response)
                    if paused(&response).is_none()
                        && answered_by_host(response.status().as_u16()) =>
                {
                    return Ok((checked(response).await?, None));
                }
                Err(error) if error.is_timeout() => {
                    eprintln!(
                        "[developer] {}'s file host did not answer GoonCave in time (connection: {})",
                        site.name,
                        error.is_connect()
                    );
                    return Err(remote(
                        "The site took too long to answer. Try again later.",
                    ));
                }
                Ok(response) => eprintln!(
                    "[developer] {}'s file host answered {} to GoonCave (cf-mitigated: {}), so its browser fetches the file",
                    site.name,
                    response.status().as_u16(),
                    response.headers().get("cf-mitigated").is_some()
                ),
                Err(error) => eprintln!(
                    "[developer] {}'s file host did not answer GoonCave (connection: {}), so its browser fetches the file",
                    site.name,
                    error.is_connect()
                ),
            }
        }
        if let Some(response) = browse_file(&target).await? {
            return Ok((checked(response).await?, None));
        }
        let original = target.clone();
        for redirect in 0..=4 {
            let client = self.client(&target).await?;
            for attempt in 0..=RETRY_DELAYS.len() {
                let slot = if limited {
                    Some(
                        SLOTS
                            .get_or_init(|| Semaphore::new(NETWORK_CONCURRENCY))
                            .acquire()
                            .await
                            .map_err(|_| remote("The request was cancelled."))?,
                    )
                } else {
                    None
                };
                pace(&target).await;
                // The site may have started a pause while this request waited for a slot.
                if let Some(error) = pausing(&target) {
                    return Err(error);
                }
                let sent = Instant::now();
                let response = client
                    .get(target.clone())
                    .headers(headers.clone())
                    .timeout(total)
                    .send()
                    .await
                    .map_err(|_| {
                        remote(
                            "The site could not be reached. Check your connection and try again.",
                        )
                    })?;
                note_response(&target, &response, sent);
                // Cloudflare in front of FurAffinity's image hosts refuses a burst of
                // thumbnails with 403 for a short while.
                let refused_burst = response.status().as_u16() == 403
                    && target
                        .host_str()
                        .is_some_and(|host| host.ends_with(".furaffinity.net"))
                    && !crate::browser::serves(&target);
                let delay = RETRY_DELAYS.get(attempt).copied();
                // A 429 is not asked again here: the site is pausing (see `pausing`).
                let checked_again = paused(&response).is_some()
                    && response.status() != reqwest::StatusCode::TOO_MANY_REQUESTS;
                if let Some(delay) = delay.filter(|_| checked_again || refused_burst) {
                    let wait = response
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok())
                        .and_then(|h| h.parse::<u64>().ok())
                        .map_or(delay, |seconds| seconds.min(10));
                    drop(slot);
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    continue;
                }
                if response.status().is_redirection() {
                    if redirect == 4 {
                        return Err(remote(
                            "The site redirected too many times. Check its address.",
                        ));
                    }
                    let location = response
                        .headers()
                        .get(LOCATION)
                        .and_then(|h| h.to_str().ok())
                        .ok_or_else(|| remote("The site returned an incomplete redirect."))?;
                    let next = target
                        .join(location)
                        .map_err(|_| remote("The site returned an invalid redirect."))?;
                    if next.origin() != original.origin()
                        || !next.username().is_empty()
                        || next.password().is_some()
                    {
                        return Err(remote("The site redirected to another address. Update its address in Accounts and try again."));
                    }
                    target = next;
                    break;
                }
                if let Some(error) = paused(&response) {
                    return Err(error);
                }
                return Ok((checked(response).await?, slot));
            }
        }
        Err(remote("The site could not complete the request."))
    }
    pub async fn bytes(&self, target: Url, headers: HeaderMap, max: usize) -> Result<Vec<u8>> {
        let (mut response, _slot) = self.fetch(target, headers, true, TIMEOUT).await?;
        if response.content_length().is_some_and(|n| n > max as u64) {
            return Err(remote("The site's response exceeds the supported size."));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| remote("The download was interrupted. Try again."))?
        {
            if bytes.len() + chunk.len() > max {
                return Err(remote("The site's response exceeds the supported size."));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
    pub async fn json(&self, target: Url, headers: HeaderMap) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.bytes(target, headers, MAX_API_BYTES).await?).map_err(|_| {
            remote("The site returned an unexpected response. Check its engine in Accounts.")
        })
    }
    pub async fn text(&self, target: Url, headers: HeaderMap) -> Result<String> {
        String::from_utf8(self.bytes(target, headers, MAX_API_BYTES).await?)
            .map_err(|_| remote("The site returned an unreadable page."))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn spaces_furaffinity_pages_but_not_its_media_hosts() {
        let media = Url::parse("https://t.furaffinity.net/1@400-1.jpg").unwrap();
        let started = tokio::time::Instant::now();
        for _ in 0..3 {
            pace(&media).await;
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        let page = Url::parse("https://www.furaffinity.net/view/1/").unwrap();
        let started = tokio::time::Instant::now();
        pace(&page).await;
        pace(&page).await;
        assert!(started.elapsed() >= Duration::from_millis(900));
    }
    #[test]
    fn only_a_refused_file_request_needs_the_browser() {
        for own in [200, 206, 404, 500, 502, 504, 522] {
            assert!(answered_by_host(own), "{own}");
        }
        for refusal in [301, 401, 403, 429] {
            assert!(!answered_by_host(refusal), "{refusal}");
        }
    }
    /// Serves one file of 30 bytes: a byte a second, or only its first byte.
    async fn slow_file(stalls: bool) -> Url {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.gif", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 30\r\n\r\n0")
                .await
                .unwrap();
            if stalls {
                std::future::pending::<()>().await;
            }
            for _ in 1..30 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if socket.write_all(b"0").await.is_err() {
                    return;
                }
            }
        });
        Url::parse(&url).unwrap()
    }
    #[tokio::test]
    async fn a_download_ends_when_its_data_stops_not_while_it_is_slow() {
        let t = Transport {
            allow_loopback: true,
        };
        let read = |url: Url| async {
            let mut response = t.download(url, HeaderMap::new()).await.unwrap();
            let mut size = 0;
            while let Some(chunk) = response.chunk().await? {
                size += chunk.len();
            }
            Ok::<_, reqwest::Error>(size)
        };
        let (slow, stalled) = tokio::join!(
            read(slow_file(false).await),
            tokio::time::timeout(TIMEOUT * 2, read(slow_file(true).await))
        );
        assert_eq!(slow.unwrap(), 30);
        assert!(stalled
            .expect("the stalled download never ended")
            .unwrap_err()
            .is_timeout());
    }
    #[test]
    fn a_pause_after_a_429_doubles_and_follows_what_the_site_asks_up_to_a_limit() {
        assert_eq!(pause_after(1, None), Duration::from_secs(5));
        assert_eq!(pause_after(3, None), Duration::from_secs(20));
        assert_eq!(
            pause_after(1, Some(Duration::from_secs(30))),
            Duration::from_secs(30)
        );
        assert_eq!(pause_after(40, None), LONGEST_PAUSE);
        assert_eq!(
            pause_after(1, Some(Duration::from_secs(3600))),
            LONGEST_PAUSE
        );
    }
    #[test]
    fn a_success_sent_before_a_429_does_not_end_the_pause() {
        let target = Url::parse("https://pause.example/posts").unwrap();
        let before = Instant::now();
        note(&target, 429, None, before);
        note(&target, 200, None, before);
        assert!(pausing(&target).is_some());
        note(&target, 200, None, Instant::now());
        assert!(pausing(&target).is_none());
    }
    #[test]
    fn answers_to_requests_sent_before_the_pause_add_no_strike() {
        let target = Url::parse("https://burst.example/posts").unwrap();
        let before = Instant::now();
        for _ in 0..4 {
            note(&target, 429, None, before);
        }
        let strikes =
            |target: &Url| LIMITED.lock().unwrap().as_ref().unwrap()[&site_key(target)].strikes;
        assert_eq!(strikes(&target), 1);
        note(&target, 429, None, Instant::now());
        assert_eq!(strikes(&target), 2);
    }
    #[tokio::test]
    async fn requests_waiting_for_a_slot_are_not_sent_once_the_site_pauses() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let app = axum::Router::new().fallback(|| async {
            ASKED.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(200)).await;
            axum::http::StatusCode::TOO_MANY_REQUESTS
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let t = Transport {
            allow_loopback: true,
        };
        let asks = (0..3 * NETWORK_CONCURRENCY).map(|i| {
            let target = Url::parse(&format!("{base}/{i}.jpg")).unwrap();
            t.bytes(target, HeaderMap::new(), 1024)
        });
        for answer in futures_util::future::join_all(asks).await {
            assert!(answer.is_err());
        }
        // Other tests may hold some of the shared slots, so fewer can be sent at first.
        let asked = ASKED.load(Ordering::SeqCst);
        assert!(
            (1..=NETWORK_CONCURRENCY).contains(&asked),
            "asked {asked} times"
        );
        task.abort();
    }
    #[tokio::test]
    async fn a_site_that_answered_429_is_asked_nothing_until_its_pause_ends() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let app = axum::Router::new().route(
            "/posts",
            axum::routing::get(|| async {
                ASKED.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::TOO_MANY_REQUESTS
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target =
            Url::parse(&format!("http://{}/posts", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let t = Transport {
            allow_loopback: true,
        };
        let limited = |r: Result<reqwest::Response>| {
            matches!(
                r,
                Err(Error::Refused {
                    code: "BOORU_RATE_LIMITED",
                    ..
                })
            )
        };

        assert!(limited(t.download(target.clone(), HeaderMap::new()).await));
        let asked = ASKED.load(Ordering::SeqCst);
        assert_eq!(asked, 1, "the request asked again during its own pause");
        // Another part of the app asks the same site while it pauses.
        assert!(limited(t.download(target.clone(), HeaderMap::new()).await));
        let write = t.write(target.clone(), HeaderMap::new(), reqwest::Method::GET, None);
        assert!(limited(write.await));
        assert_eq!(
            ASKED.load(Ordering::SeqCst),
            asked,
            "the site was asked again"
        );

        note(&target, 200, None, Instant::now());
        assert!(limited(t.download(target.clone(), HeaderMap::new()).await));
        assert!(
            ASKED.load(Ordering::SeqCst) > asked,
            "the pause did not end"
        );
        task.abort();
    }
    #[test]
    fn a_file_from_the_browser_engine_says_what_it_is() {
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F', 0];
        let response = file_response(200, jpeg).unwrap();
        assert_eq!(
            response.headers()[reqwest::header::CONTENT_TYPE],
            "image/jpeg"
        );
        let page = file_response(200, b"<html>check</html>".to_vec()).unwrap();
        let page_type = page.headers().get(reqwest::header::CONTENT_TYPE);
        assert!(page_type.is_none_or(|t| !t.to_str().unwrap().starts_with("image/")));
    }
    #[test]
    fn an_offline_site_error_carries_a_code_and_others_do_not() {
        assert_eq!(site_error("s", "Site", OFFLINE)["code"], "SITE_OFFLINE");
        assert!(site_error("s", "Site", status_message(403))["code"].is_null());
    }
    #[tokio::test]
    async fn an_offline_site_is_named_as_offline_not_as_a_refusal() {
        for status in [502, 503, 504, 522] {
            assert!(status_message(status).contains("offline"), "{status}");
        }
        assert!(status_message(500).contains("problem of its own"));
        let answer = |status: u16, page: &'static str| {
            reqwest::Response::from(
                axum::http::Response::builder()
                    .status(status)
                    .body(page)
                    .unwrap(),
            )
        };
        let error = rejected(answer(503, ""), "refused").await.to_string();
        assert!(error.contains("offline"), "{error}");
        assert_eq!(
            rejected(answer(403, "<title>Denied</title>"), "refused")
                .await
                .to_string(),
            "refused"
        );
        assert_eq!(
            rejected(
                answer(403, "<title>FA is temporarily offline!</title>"),
                "refused"
            )
            .await
            .to_string(),
            OFFLINE
        );
    }
    #[test]
    fn blocks_private_reserved_and_embedded_targets() {
        for addr in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "198.18.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::",
            "2001:db8::1",
            "64:ff9b::7f00:1",
        ] {
            assert!(!public_ip(addr.parse().unwrap()), "{addr}");
        }
        for addr in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_ip(addr.parse().unwrap()));
        }
    }
    #[tokio::test]
    async fn requests_to_one_site_share_a_connection() {
        use axum::{extract::ConnectInfo, routing::get, Router};
        let peers = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = peers.clone();
        let app = Router::new().route(
            "/",
            get(
                move |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                    seen.lock().unwrap().push(peer);
                    "ok"
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap()
        });
        let t = Transport {
            allow_loopback: true,
        };
        for _ in 0..2 {
            t.text(url.clone(), HeaderMap::new()).await.unwrap();
        }
        let peers = peers.lock().unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0], peers[1]);
        task.abort();
    }
    #[tokio::test]
    async fn an_offline_page_behind_a_refusal_names_the_outage_not_the_account() {
        use axum::{http::StatusCode, routing::get, Router};
        let app = Router::new()
            .route(
                "/offline",
                get(|| async {
                    (
                        StatusCode::FORBIDDEN,
                        "<!doctype html><html><title>FA is temporarily offline!</title><p>Back soon</p>",
                    )
                }),
            )
            .route(
                "/denied",
                get(|| async { (StatusCode::FORBIDDEN, "<title>Access denied</title>") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let t = Transport {
            allow_loopback: true,
        };
        let message = |path: &str| {
            let t = t.clone();
            let url = Url::parse(&format!("{base}{path}")).unwrap();
            async move {
                match t.download(url, HeaderMap::new()).await {
                    Err(Error::Remote(m)) => m,
                    _ => panic!("expected a remote error"),
                }
            }
        };
        assert_eq!(message("/offline").await, OFFLINE);
        assert_eq!(message("/denied").await, status_message(403));
        task.abort();
    }
    #[tokio::test]
    async fn names_a_cloudflare_challenge_instead_of_blaming_credentials() {
        use axum::{http::StatusCode, response::IntoResponse, routing::get, Router};
        let flaky = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new()
            .route(
                "/challenge",
                get(|| async {
                    (
                        StatusCode::FORBIDDEN,
                        [("cf-mitigated", "challenge")],
                        "<title>Just a moment...</title>",
                    )
                }),
            )
            .route("/denied", get(|| async { StatusCode::FORBIDDEN }))
            .route("/busy", get(|| async { StatusCode::TOO_MANY_REQUESTS }))
            .route(
                "/flaky",
                get(move || {
                    let hits = flaky.clone();
                    async move {
                        // Only the first request of each pair is challenged.
                        if hits
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                            .is_multiple_of(2)
                        {
                            (StatusCode::FORBIDDEN, [("cf-mitigated", "challenge")]).into_response()
                        } else {
                            StatusCode::OK.into_response()
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let t = Transport {
            allow_loopback: true,
        };
        let message = |r: Result<reqwest::Response>| match r {
            Err(Error::Remote(m)) => m,
            _ => panic!("expected a remote error"),
        };
        let at = |path: &str| Url::parse(&format!("{base}{path}")).unwrap();
        let code = |r: Result<reqwest::Response>| match r {
            Err(Error::Refused { code, message }) => (code, message),
            _ => panic!("expected a refusal the client can retry"),
        };
        // A favorite is a write: it must carry the code too, or the client
        // shows the error at once instead of retrying.
        for (path, expected) in [
            ("/challenge", "BOORU_CAPTCHA"),
            ("/busy", "BOORU_RATE_LIMITED"),
        ] {
            assert_eq!(
                code(t.download(at(path), HeaderMap::new()).await).0,
                expected
            );
            assert_eq!(
                code(
                    t.write(at(path), HeaderMap::new(), reqwest::Method::GET, None)
                        .await
                )
                .0,
                expected
            );
        }
        // The 429s above left the site pausing; a later success is what ends that.
        note(&at("/"), 200, None, Instant::now());
        // Cloudflare challenges only some requests: a later attempt goes through.
        assert!(t.download(at("/flaky"), HeaderMap::new()).await.is_ok());
        assert!(t
            .write(at("/flaky"), HeaderMap::new(), reqwest::Method::GET, None)
            .await
            .is_ok());
        let (_, challenged) = code(t.download(at("/challenge"), HeaderMap::new()).await);
        assert!(challenged.contains("Cloudflare"), "{challenged}");
        assert!(!challenged.contains("API key"), "{challenged}");
        let denied = message(
            t.download(
                Url::parse(&format!("{base}/denied")).unwrap(),
                HeaderMap::new(),
            )
            .await,
        );
        assert!(denied.contains("API key"), "{denied}");
        task.abort();
    }
}
