use crate::{
    booru_http::{self, Transport},
    boorus::Site,
    Error, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::{
    header::{HeaderMap, HeaderValue, AUTHORIZATION, COOKIE, REFERER},
    Url,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};
use time::{format_description::well_known::Rfc3339, Date, Month, OffsetDateTime};

mod normalize;
mod requests;
pub(crate) use {normalize::*, requests::*};

#[derive(Clone, Debug)]
pub(crate) struct Search {
    pub tags: Vec<String>,
    pub sort: String,
    pub window: String,
    pub date: Date,
    pub page: usize,
    pub limit: usize,
    /// Only posts with a lower ID, newest first; `page` is then ignored. Engines without
    /// [`pages_by_id`] ignore it.
    pub before: Option<u64>,
}
impl Default for Search {
    fn default() -> Self {
        Self {
            tags: vec![],
            sort: "new".into(),
            window: "day".into(),
            date: OffsetDateTime::now_utc().date(),
            page: 1,
            limit: 40,
            before: None,
        }
    }
}
pub(crate) fn date(raw: &str) -> Result<Date> {
    let invalid = || Error::Invalid("Use a valid calendar date in YYYY-MM-DD format.".into());
    if raw.len() != 10
        || raw.as_bytes()[4] != b'-'
        || raw.as_bytes()[7] != b'-'
        || !raw
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return Err(invalid());
    }
    Date::from_calendar_date(
        raw[0..4]
            .parse::<i32>()
            .ok()
            .filter(|n| (1..9999).contains(n))
            .ok_or_else(invalid)?,
        Month::try_from(raw[5..7].parse::<u8>().map_err(|_| invalid())?).map_err(|_| invalid())?,
        raw[8..10].parse().map_err(|_| invalid())?,
    )
    .map_err(|_| invalid())
}
pub(crate) fn period(s: &Search) -> Option<(Date, Date)> {
    if s.window == "all" {
        return None;
    }
    let d = s.date;
    let (start, end) = match s.window.as_str() {
        "week" => {
            let start = d - time::Duration::days(d.weekday().number_days_from_monday().into());
            (start, start + time::Duration::days(6))
        }
        "month" => {
            let start = Date::from_calendar_date(d.year(), d.month(), 1).unwrap();
            let next = if d.month() == Month::December {
                Date::from_calendar_date(d.year() + 1, Month::January, 1).unwrap()
            } else {
                Date::from_calendar_date(d.year(), d.month().next(), 1).unwrap()
            };
            (start, next - time::Duration::days(1))
        }
        "year" => (
            Date::from_calendar_date(d.year(), Month::January, 1).unwrap(),
            Date::from_calendar_date(d.year(), Month::December, 31).unwrap(),
        ),
        _ => (d, d),
    };
    Some((start, end))
}
fn date_tag(start: Date, end: Date) -> String {
    if start == end {
        format!("date:{start}")
    } else {
        format!("date:{start}..{end}")
    }
}
pub(crate) fn endpoint(site: &Site, path: &str) -> Result<Url> {
    Url::parse(&format!("{}{}", site.base.trim_end_matches('/'), path))
        .map_err(|_| booru_http::remote("The site has an invalid API address."))
}
pub(crate) fn headers(site: &Site, media: bool) -> Result<HeaderMap> {
    let mut h = HeaderMap::new();
    let mut put = |key: reqwest::header::HeaderName, value: String| -> Result<()> {
        h.insert(
            key,
            HeaderValue::from_str(&value).map_err(|_| {
                Error::Invalid(
                    "The saved credentials contain invalid characters. Update Accounts.".into(),
                )
            })?,
        );
        Ok(())
    };
    if media {
        put(REFERER, format!("{}/", website(site).trim_end_matches('/')))?;
        return Ok(h);
    }
    match site.engine.as_str() {
        "e621" | "danbooru" | "szurubooru" => {
            if let (Some(username), Some(key)) = (&site.username, &site.key) {
                put(
                    AUTHORIZATION,
                    format!(
                        "{} {}",
                        if site.engine == "szurubooru" {
                            "Token"
                        } else {
                            "Basic"
                        },
                        STANDARD.encode(format!("{username}:{key}"))
                    ),
                )?;
            }
        }
        "sankaku" => {
            if let Some(key) = &site.key {
                put(AUTHORIZATION, format!("Bearer {key}"))?;
            }
        }
        "philomena" => {
            if let Some(key) = &site.key {
                put(
                    reqwest::header::HeaderName::from_static("x-philomena-api-key"),
                    key.clone(),
                )?;
            }
        }
        "furaffinity" => {
            if let Some(cookie) = &site.cookie {
                put(COOKIE, cookie.clone())?;
            }
        }
        _ => {}
    }
    Ok(h)
}
pub(crate) fn web_headers(site: &Site) -> Result<HeaderMap> {
    let mut h = headers(site, false)?;
    if let Some(cookie) = &site.cookie {
        h.insert(
            COOKIE,
            HeaderValue::from_str(cookie).map_err(|_| {
                Error::Invalid("Update the saved session cookie in Accounts.".into())
            })?,
        );
    }
    Ok(h)
}
pub(crate) fn website(site: &Site) -> String {
    website_of(&site.engine, &site.base)
}
/// The address of the site's web pages, which differs from its API's on Rule34.
pub(crate) fn website_of(engine: &str, base: &str) -> String {
    if engine == "gelbooru"
        && Url::parse(base).is_ok_and(|u| u.host_str() == Some("api.rule34.xxx"))
    {
        "https://rule34.xxx".into()
    } else {
        base.to_owned()
    }
}
pub(crate) fn post_url(site: &Site, id: &str) -> Result<String> {
    let path = match site.engine.as_str() {
        "e621" | "danbooru" => format!("/posts/{id}"),
        "gelbooru" => format!("/index.php?page=post&s=view&id={id}"),
        "moebooru" | "sankaku" => format!("/post/show/{id}"),
        "philomena" => format!("/images/{id}"),
        "shimmie" => format!("/post/view/{id}"),
        "szurubooru" => format!("/post/{id}"),
        _ => format!("/view/{id}/"),
    };
    Ok(format!("{}{}", website(site).trim_end_matches('/'), path))
}
#[cfg(test)]
mod tests;
