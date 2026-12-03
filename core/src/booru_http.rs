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

mod address;
pub use address::{local_sites_allowed, LOCAL_SITES};
mod pacing;
mod transport;
use pacing::*;
pub(crate) use {address::*, transport::*};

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
#[cfg(test)]
mod tests;
