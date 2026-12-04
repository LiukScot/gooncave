//! Media served to Explore through this device: originals, previews and animated tiles.

use super::*;

pub(super) async fn media(
    State(db): State<Database>,
    Query(q): Query<QueryMap>,
    request: axum::extract::Request,
) -> Result<Response> {
    let raw = query_text(&q, "u", 8000)?
        .ok_or_else(|| Error::Invalid("The media address is missing.".into()))?;
    let sig = query_text(&q, "s", 64)?
        .and_then(signature_bytes)
        .ok_or_else(|| Error::Invalid("The media link is incomplete. Search again.".into()))?;
    let Some(site) = require_site(&db, &q).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    if !verified(&media_key(&db).await?, &site.id, raw, &sig) {
        return Ok((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"This media link is invalid. Search again to load the post."})),
        )
            .into_response());
    }
    let url = booru_http::url(raw)?;
    let mut headers = booru_engines::headers(&site, true)?;
    let motion = q.get("motion").is_some_and(|value| value == "1");
    let range = request.headers().get(header::RANGE).cloned();
    let key = format!(
        "media:{}:{raw}{}",
        site.id,
        if motion { "#motion" } else { "" }
    );
    if range.is_none() {
        if let Some(entry) = cache::get(&db, &key).await? {
            return Ok(picture(entry.mime, entry.bytes.into()));
        }
    }
    if motion {
        let _slot = MOTION_SLOTS
            .acquire()
            .await
            .map_err(|_| booru_http::remote("The thumbnail request was cancelled."))?;
        let response = Transport::default().download(url, headers).await?;
        let (mime, bytes) = motion_preview(response, &db.library().temp).await?;
        return Ok(kept(&db, &key, mime, bytes));
    }
    if let Some(range) = range.clone() {
        headers.insert(header::RANGE, range);
    }
    let slot = if proxied(&site) {
        &MEDIA_SLOTS
    } else {
        &CDN_SLOTS
    }
    .acquire()
    .await
    .map_err(|_| booru_http::remote("The media request was cancelled."))?;
    // A whole picture or a playing video can take longer than a page; only a stalled one fails.
    let response = Transport::default().download(url, headers).await?;
    let status = response.status();
    let h = response.headers().clone();
    let mime = h
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or("");
    let allowed = matches!(
        mime,
        "image/jpeg"
            | "image/png"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "video/mp4"
            | "video/webm"
            | "video/quicktime"
    );
    if !allowed {
        return Err(booru_http::remote("The provider did not return a supported image or video. Open its original post to check availability."));
    }
    let max = if mime.starts_with("video/") {
        MAX_VIDEO_BYTES
    } else {
        MAX_IMAGE_BYTES
    };
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(booru_http::remote(
            "This media file exceeds the supported size. Open the original post.",
        ));
    }
    // Pictures are kept whole; videos stream, in ranges, without being kept.
    if range.is_none() && status == StatusCode::OK && mime.starts_with("image/") {
        let mime = mime.to_owned();
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| booru_http::remote("The media download was interrupted."))?
        {
            if bytes.len() + chunk.len() > max {
                return Err(booru_http::remote("Media size limit exceeded"));
            }
            bytes.extend_from_slice(&chunk);
        }
        drop(slot);
        return Ok(kept(&db, &key, mime, bytes));
    }
    // A stream lasts as long as the video plays: it must not keep a slot from the tiles.
    drop(slot);
    let stream = futures_util::stream::try_unfold(
        (response, 0usize),
        move |(mut response, size)| async move {
            let chunk = response
                .chunk()
                .await
                .map_err(|_| std::io::Error::other("Media download interrupted"))?;
            match chunk {
                Some(chunk) if size + chunk.len() <= max => {
                    let next = size + chunk.len();
                    Ok(Some((chunk, (response, next))))
                }
                Some(_) => Err(std::io::Error::other("Media size limit exceeded")),
                None => Ok(None),
            }
        },
    );
    let mut result = (status, Body::from_stream(stream)).into_response();
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(value) = h.get(&name) {
            result.headers_mut().insert(name, value.clone());
        }
    }
    result.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline"),
    );
    if status == StatusCode::OK {
        result.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(SIGNED_MEDIA_CACHE),
        );
    }
    Ok(result)
}

/// A signed link always names the same file, so the webview keeps it and a grid seen before
/// loads without asking the core again.
pub(super) const SIGNED_MEDIA_CACHE: &str = "private, max-age=2592000, immutable";

/// A whole picture or motion preview of a signed link.
pub(super) fn picture(mime: String, bytes: axum::body::Bytes) -> Response {
    let mut response = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(SIGNED_MEDIA_CACHE),
    );
    response
}

/// Answers with media and keeps it in the cache once the answer is on its way.
pub(super) fn kept(db: &Database, key: &str, mime: String, bytes: Vec<u8>) -> Response {
    let bytes = axum::body::Bytes::from(bytes);
    let (db, key, saved, kind) = (db.clone(), key.to_owned(), bytes.clone(), mime.clone());
    tokio::spawn(async move {
        // The picture still shows when it cannot be kept.
        if let Err(error) = cache::put(&db, &key, "media", &kind, &saved).await {
            eprintln!("[developer] Cannot keep a picture in the cache: {error}");
        }
    });
    picture(mime, bytes)
}

/// The video a GIF plays as in a grid: its type and bytes.
pub(super) async fn motion_preview(
    mut response: reqwest::Response,
    temp: &std::path::Path,
) -> Result<(String, Vec<u8>)> {
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|length| length > MAX_IMAGE_BYTES as u64)
    {
        return Err(booru_http::remote(
            "The animated preview is unavailable. Open the original post.",
        ));
    }
    tokio::fs::create_dir_all(temp).await?;
    let work = tempfile::tempdir_in(temp)?;
    let gif = work.path().join("source.gif");
    let mut file = tokio::fs::File::create(&gif).await?;
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| booru_http::remote("The animated preview download was interrupted."))?
    {
        size += chunk.len();
        if size > MAX_IMAGE_BYTES {
            return Err(booru_http::remote(
                "The animated preview is too large. Open the original post.",
            ));
        }
        file.write_all(&chunk).await?;
    }
    // Tokio finishes writes in the background; without this the file read next can still be empty.
    file.flush().await?;
    drop(file);
    let mut header = [0; 6];
    let mut source = tokio::fs::File::open(&gif).await?;
    if source.read_exact(&mut header).await.is_err() || !matches!(&header, b"GIF87a" | b"GIF89a") {
        return Err(booru_http::remote(
            "The provider did not return a GIF. Open the original post.",
        ));
    }
    drop(source);
    let extension = crate::media::motion_extension();
    let output = work.path().join(format!("preview.{extension}"));
    crate::media::encode_motion(&gif, &output, false).await?;
    if tokio::fs::metadata(&output).await?.len() > MAX_IMAGE_BYTES as u64 {
        return Err(booru_http::remote(
            "The animated preview is too large. Open the original post.",
        ));
    }
    let mime = if extension == "mp4" {
        "video/mp4"
    } else {
        "video/webm"
    };
    Ok((mime.to_owned(), tokio::fs::read(output).await?))
}
