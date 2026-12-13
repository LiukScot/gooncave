use crate::{
    booru_http::{self, Transport, MAX_API_BYTES},
    source_matches::{self, Match},
    Error, Result,
};
use reqwest::{
    multipart::{Form, Part},
    Url,
};

const SAUCENAO: &str = "https://saucenao.com/search.php";
const FLUFFLE: &str = "https://api.fluffle.xyz/exact-search-by-file";
pub(crate) const REQUEST_LIMIT: &str =
    "Image search has reached its request limit. Wait before trying again.";
pub(crate) const SAUCE_DAILY_LIMIT: &str =
    "SauceNAO's daily search limit is reached. Try again later.";
pub(crate) const SAUCE_SHORT_LIMIT: &str =
    "SauceNAO allows only a few searches every 30 seconds. Wait a moment, then try again.";
pub(crate) const UNREACHABLE: &str =
    "Image search could not be reached. Check your connection and try again.";
pub(crate) const OFFLINE: &str = "Image search is offline or under maintenance. Try again later.";

/// The searches SauceNAO says are left in its 30-second window (`short`) and in its day (`long`).
/// Fluffle reports none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Quota {
    pub short: Option<i64>,
    pub long: Option<i64>,
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub matches: Vec<Match>,
    pub quota: Quota,
}

fn quota(header: &serde_json::Value) -> Quota {
    let left = |name: &str| {
        let value = &header[name];
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            .filter(|left| *left >= 0)
    };
    Quota {
        short: left("short_remaining"),
        long: left("long_remaining"),
    }
}

pub(crate) async fn search(
    transport: &Transport,
    provider: &str,
    key: Option<&str>,
    image: Vec<u8>,
) -> Result<Answer> {
    let address = match provider {
        "SAUCENAO" => SAUCENAO,
        "FLUFFLE" => FLUFFLE,
        _ => return Err(Error::Invalid("Choose SauceNAO or Fluffle.".into())),
    };
    upload(
        transport,
        transport.media_url(address)?,
        provider,
        key,
        image,
    )
    .await
}

pub(crate) async fn upload(
    transport: &Transport,
    address: Url,
    provider: &str,
    key: Option<&str>,
    image: Vec<u8>,
) -> Result<Answer> {
    if image.is_empty() || image.len() > 2 * 1024 * 1024 {
        return Err(Error::Invalid(
            "Image search needs a prepared image smaller than 2 MiB.".into(),
        ));
    }
    let part = Part::bytes(image)
        .file_name("image.png")
        .mime_str("image/png")
        .map_err(|_| Error::Storage("Cannot prepare the image upload.".into()))?;
    let form = match provider {
        "SAUCENAO" => {
            let key = key.filter(|s| !s.is_empty()).ok_or(Error::Unavailable(
                "Add your SauceNAO API key in Settings → File sources before searching.",
            ))?;
            Form::new()
                .part("file", part)
                .text("output_type", "2")
                .text("numres", "6")
                .text("db", "999")
                .text("dedupe", "2")
                .text("api_key", key.to_owned())
        }
        "FLUFFLE" => Form::new().part("File", part).text("Limit", "8"),
        _ => return Err(Error::Invalid("Choose SauceNAO or Fluffle.".into())),
    };
    // Upload once: repeating a timed-out request can consume the provider's daily quota twice.
    let response = transport
        .client(&address)
        .await?
        .post(address)
        .header("Accept", "application/json")
        .multipart(form)
        .send()
        .await
        .map_err(|_| booru_http::remote(UNREACHABLE))?;
    if response.status().as_u16() == 429 && provider == "SAUCENAO" {
        // SauceNAO names the exhausted window in the message and sends no reset time.
        let body = read(response).await.unwrap_or_default();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let message = value["header"]["message"].as_str().unwrap_or_default();
        return Err(booru_http::remote(if message.contains("Daily") {
            SAUCE_DAILY_LIMIT
        } else if message.contains("every 30 seconds") {
            SAUCE_SHORT_LIMIT
        } else {
            REQUEST_LIMIT
        }));
    }
    if !response.status().is_success() {
        return Err(booru_http::remote(match response.status().as_u16() {
            401 | 403 => {
                "Image search refused access. Check the API key in Settings → File sources."
            }
            429 => REQUEST_LIMIT,
            400 | 415 | 422 => "Image search could not read this image. Try another file.",
            502..=504 | 520..=530 => OFFLINE,
            _ => "Image search could not finish. Try again later.",
        }));
    }
    let bytes = read(response).await?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
        booru_http::remote("Image search returned an unreadable answer. Try again later.")
    })?;
    if provider == "SAUCENAO" && value["header"]["status"].as_i64().is_some_and(|s| s < 0) {
        return Err(booru_http::remote(
            "SauceNAO could not search this image. Check your API key or try again later.",
        ));
    }
    Ok(Answer {
        matches: source_matches::parse(provider, &value)?,
        quota: quota(&value["header"]),
    })
}

async fn read(mut response: reqwest::Response) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_API_BYTES as u64)
    {
        return Err(booru_http::remote("Image search returned too much data."));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| booru_http::remote("The image search answer was interrupted. Try again."))?
    {
        if bytes.len() + chunk.len() > MAX_API_BYTES {
            return Err(booru_http::remote("Image search returned too much data."));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
