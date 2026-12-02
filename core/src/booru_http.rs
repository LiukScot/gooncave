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

mod responses;
pub(crate) use responses::*;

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
    pub async fn get(&self, target: Url, headers: HeaderMap) -> Result<reqwest::Response> {
        Ok(self.fetch(target, headers, false, TIMEOUT).await?.0)
    }
    /// [`Self::get`] for a whole file: a slow download goes on while its data keeps coming.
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
mod tests;
