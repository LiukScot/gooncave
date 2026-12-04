//! Per-site pauses after rate limits, and the pace of page requests.

use super::*;

/// A site that answered 429 is asked nothing for this long, doubled for each 429 in a row.
pub(super) const FIRST_PAUSE: Duration = Duration::from_secs(5);
pub(super) const LONGEST_PAUSE: Duration = Duration::from_secs(5 * 60);
/// A site's pause after a 429.
pub(super) struct Pause {
    pub(super) since: Instant,
    pub(super) until: Instant,
    /// Its 429s in a row.
    pub(super) strikes: u32,
}
/// Sites pausing after a 429, by host and port.
pub(super) static LIMITED: std::sync::Mutex<Option<HashMap<String, Pause>>> =
    std::sync::Mutex::new(None);

pub(super) fn site_key(target: &Url) -> String {
    format!(
        "{}:{}",
        target.host_str().unwrap_or_default(),
        target.port_or_known_default().unwrap_or_default()
    )
}

pub(super) fn rate_limited() -> Error {
    Error::Refused {
        code: "BOORU_RATE_LIMITED",
        message: "The site is limiting requests. Wait a moment and try again.".into(),
    }
}

/// How long a site is left alone after its `strikes`-th 429 in a row; `asked` is its Retry-After.
pub(super) fn pause_after(strikes: u32, asked: Option<Duration>) -> Duration {
    FIRST_PAUSE
        .saturating_mul(1 << strikes.saturating_sub(1).min(16))
        .max(asked.unwrap_or_default())
        .min(LONGEST_PAUSE)
}

/// The error for a site still pausing after a 429. Every part of the app asks the sites on its
/// own, so without this each one keeps sending requests the site only answers with another 429.
pub(super) fn pausing(target: &Url) -> Option<Error> {
    let sites = LIMITED.lock().unwrap_or_else(|p| p.into_inner());
    let pause = sites.as_ref()?.get(&site_key(target))?;
    (Instant::now() < pause.until).then(rate_limited)
}

/// Records a site's answer to a request `sent` then: a 429 starts or lengthens its pause, a
/// success ends it. A success sent before the pause began says nothing about the limit.
pub(super) fn note(target: &Url, status: u16, asked: Option<Duration>, sent: Instant) {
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

pub(super) fn note_response(target: &Url, response: &reqwest::Response, sent: Instant) {
    let asked = response
        .headers()
        .get("retry-after")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<u64>().ok())
        .map(Duration::from_secs);
    note(target, response.status().as_u16(), asked, sent);
}

pub(super) async fn pace(target: &Url) {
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
