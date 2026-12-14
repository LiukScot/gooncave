//! Reading site answers: errors, challenge pages and files.

use super::*;

/// Whether the site answered that the requested post does not exist.
pub(crate) fn is_not_found(error: &Error) -> bool {
    matches!(error, Error::Remote(message) if message == NOT_FOUND)
}

pub(crate) const OFFLINE: &str = "The site is offline or under maintenance. Try again later.";
pub(super) const NO_ANSWER: &str =
    "The site's answer was interrupted. Check the post on the original site before retrying.";
pub(super) const LOOKUP_TIMED_OUT: &str =
    "The site's address lookup timed out. Check your connection and try again.";
const SITE_FAULT: &str = "The site has a problem of its own and could not answer. Try again later.";
/// A search the site finds too long or too broad: about the search, not the account.
pub(crate) const SEARCH_REFUSED: &str =
    "The site refused this search. Reduce the number of tags or change the search terms.";

/// Whether `error` says nothing about the post asked for: the site did not answer, is down, has
/// a fault of its own or asks for a pause, or the browser that reads it stopped. The same request may work later.
pub(crate) fn site_unavailable(error: &Error) -> bool {
    match error {
        Error::Refused { .. } => true,
        Error::Remote(message) => [
            OFFLINE,
            NO_ANSWER,
            LOOKUP_TIMED_OUT,
            crate::browser::UNREACHABLE,
            crate::browser::STOPPED,
            SITE_FAULT,
        ]
        .contains(&message.as_str()),
        _ => false,
    }
}

/// A site that failed, as the app lists it beside the results. `code` is `SITE_OFFLINE` when
/// the site is down, so the app does not send the person to check an account that is fine.
pub(crate) fn site_error(site_id: &str, site_name: &str, error: &str) -> serde_json::Value {
    let code = (error == OFFLINE).then_some("SITE_OFFLINE");
    serde_json::json!({"siteId": site_id, "siteName": site_name, "error": error, "code": code})
}

/// What a failed answer means for the person, by HTTP status.
pub(super) fn status_message(status: u16) -> &'static str {
    match status {
        401 | 403 => "The site refused access. Check your API key or session in Accounts; it may also require a browser verification.",
        404 => NOT_FOUND,
        422 => SEARCH_REFUSED,
        429 => "The site is limiting requests. Wait a moment and try again.",
        // Gateways and Cloudflare (520-530) answer these when the site behind them is down.
        502..=504 | 520..=530 => OFFLINE,
        500..=599 => SITE_FAULT,
        _ => "The site could not complete the request. Try again later.",
    }
}

/// Whether a file host's `status` is its own answer, which a browser would get too: the file,
/// its absence, or a fault of the host. Any other may be Cloudflare refusing GoonCave.
pub(super) fn answered_by_host(status: u16) -> bool {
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
pub(super) const USER_NOT_FOUND_PAGE: &str = "This user cannot be found.";
pub(super) const ERROR_PAGE_READ: usize = 64 * 1024;

/// The start of an error page, enough to read what it says.
pub(super) async fn error_page(mut response: reqwest::Response) -> String {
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
pub(super) fn offline_page(page: &str) -> bool {
    let lower = page.to_ascii_lowercase();
    let title = lower
        .split_once("<title")
        .and_then(|(_, rest)| rest.split_once("</title>"))
        .map_or("", |(title, _)| title);
    title.contains("offline") || title.contains("maintenance")
}

/// The response when it succeeded; otherwise what its status, and for a refusal its page, means.
pub(super) async fn checked(response: reqwest::Response) -> Result<reqwest::Response> {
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
pub(super) async fn browse(target: &Url, headers: &HeaderMap) -> Result<Option<reqwest::Response>> {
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
pub(super) async fn browse_file(target: &Url) -> Result<Option<reqwest::Response>> {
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
pub(super) fn file_response(status: u16, body: Vec<u8>) -> Result<reqwest::Response> {
    let mut response = axum::http::Response::builder().status(status);
    if let Some(kind) = infer::get(&body) {
        response = response.header(reqwest::header::CONTENT_TYPE, kind.mime_type());
    }
    let response = response
        .body(body)
        .map_err(|_| remote("The site returned an invalid status."))?;
    Ok(response.into())
}
