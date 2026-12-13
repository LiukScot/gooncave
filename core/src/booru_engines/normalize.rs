//! Turning the post JSON of each booru engine into one shape.

use super::*;

pub(crate) fn id(v: &Value) -> Result<String> {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.as_u64().is_some() => n.to_string(),
        _ => {
            return Err(booru_http::remote(
                "The site returned a post with an invalid ID.",
            ))
        }
    };
    if s.is_empty()
        || s.len() > 50
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(booru_http::remote(
            "The site returned a post with an invalid ID.",
        ));
    }
    Ok(s)
}
pub(super) fn number(v: &Value) -> Value {
    let n = v
        .as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()));
    n.filter(|n| n.is_finite())
        .map_or(Value::Null, |n| json!(n))
}
pub(super) fn boolean(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| {
        v.as_i64().is_some_and(|n| n != 0) || v.as_str().is_some_and(|s| s == "true" || s == "1")
    })
}
pub(super) fn parent(v: &Value) -> Result<Value> {
    if v.is_null() || v == 0 || v == "0" || v == "" {
        Ok(Value::Null)
    } else {
        Ok(json!(id(v)?))
    }
}
pub(super) fn timestamp(v: &Value) -> Value {
    if let Some(s) = v.as_str() {
        // Gelbooru: "Tue Nov 17 15:00:51 +0100 2026".
        let gelbooru = time::format_description::parse_borrowed::<2>(
            "[weekday repr:short] [month repr:short] [day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute] [year]",
        )
        .expect("valid format");
        if let Ok(date) = OffsetDateTime::parse(s, &Rfc3339)
            .or_else(|_| OffsetDateTime::parse(s, &time::format_description::well_known::Rfc2822))
            .or_else(|_| OffsetDateTime::parse(s, &gelbooru))
        {
            return date.format(&Rfc3339).map_or(Value::Null, |s| json!(s));
        }
    }
    let seconds = v
        .as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .or_else(|| v["s"].as_i64());
    seconds
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        .and_then(|d| d.format(&Rfc3339).ok())
        .map_or(Value::Null, |s| json!(s))
}
pub(super) fn media(site: &Site, v: &Value) -> Result<Value> {
    let Some(s) = v.as_str().filter(|s| !s.is_empty()) else {
        if !v.is_null() && !v.is_string() {
            return Err(booru_http::remote(
                "The site returned an invalid media address.",
            ));
        }
        return Ok(Value::Null);
    };
    let base = Url::parse(&format!("{}/", site.base.trim_end_matches('/')))
        .map_err(|_| booru_http::remote("Invalid site address."))?;
    let url = base
        .join(s)
        .map_err(|_| booru_http::remote("The site returned an invalid media address."))?;
    booru_http::url(url.as_str())
        .map_err(|_| booru_http::remote("The site returned an unsafe media address."))?;
    if site.engine == "furaffinity"
        && !url
            .host_str()
            .is_some_and(|h| h == "furaffinity.net" || h.ends_with(".furaffinity.net"))
    {
        return Err(booru_http::remote(
            "FurAffinity returned a media address outside its domains.",
        ));
    }
    Ok(json!(url.as_str()))
}
pub(super) fn fallback<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if a.is_null() || a == "" {
        b
    } else {
        a
    }
}
pub(super) fn extension(url: &Value) -> Value {
    url.as_str()
        .and_then(|s| Url::parse(s).ok())
        .and_then(|u| {
            u.path()
                .rsplit('.')
                .next()
                .filter(|s| s.len() <= 10 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                .map(str::to_lowercase)
        })
        .map_or(Value::Null, |s| json!(s))
}
pub(super) fn tag(tag: &str, category: &str) -> Value {
    json!({"tag":crate::tags::normalize(tag),"category":category})
}
pub(super) fn string_tags(v: &Value, category: &str) -> Result<Vec<Value>> {
    match v {
        Value::Null => Ok(vec![]),
        Value::String(s) => Ok(s
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| tag(s, category))
            .collect()),
        Value::Array(a) => a
            .iter()
            .map(|s| {
                s.as_str()
                    .map(|s| tag(s, category))
                    .ok_or_else(|| booru_http::remote("The site returned malformed tags."))
            })
            .collect(),
        _ => Err(booru_http::remote("The site returned malformed tags.")),
    }
}
pub(super) fn tags(engine: &str, p: &Value) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    match engine {
        "e621" => {
            let Some(groups) = p["tags"].as_object() else {
                if p["tags"].is_null() {
                    return Ok(result);
                }
                return Err(booru_http::remote(
                    "The site returned malformed tag groups.",
                ));
            };
            for (category, v) in groups {
                result.extend(string_tags(v, category)?);
            }
        }
        "danbooru" => {
            for c in ["general", "artist", "character", "copyright", "meta"] {
                result.extend(string_tags(&p[format!("tag_string_{c}")], c)?);
            }
        }
        "sankaku" if p["tags"].is_array() => {
            for entry in p["tags"].as_array().unwrap() {
                let name = entry["name"]
                    .as_str()
                    .ok_or_else(|| booru_http::remote("The site returned malformed tags."))?;
                let c = entry["type"]
                    .as_str()
                    .unwrap_or(match entry["type"].as_u64() {
                        Some(1) => "artist",
                        Some(3) => "copyright",
                        Some(4) => "character",
                        Some(5) => "meta",
                        _ => "general",
                    });
                result.push(tag(name, c));
            }
        }
        "szurubooru" => {
            if let Some(entries) = p["tags"].as_array() {
                for entry in entries {
                    result.extend(string_tags(
                        &entry["names"],
                        entry["category"].as_str().unwrap_or("general"),
                    )?);
                }
            }
        }
        "philomena" => {
            result = string_tags(&p["tags"], "general")?;
            for entry in &mut result {
                let namespace = entry["tag"]
                    .as_str()
                    .unwrap()
                    .split_once(':')
                    .map(|(namespace, _)| namespace);
                entry["category"] = json!(match namespace {
                    Some("artist") => "artist",
                    Some("oc" | "character") => "character",
                    Some("species") => "species",
                    Some("copyright" | "series") => "copyright",
                    _ => "general",
                });
            }
        }
        _ => result.extend(string_tags(&p["tags"], "general")?),
    }
    Ok(result)
}
pub(crate) fn normalize(site: &Site, p: &Value) -> Result<Value> {
    if !p.is_object() {
        return Err(booru_http::remote("The site returned a malformed post."));
    }
    let remote_id = id(&p["id"])?;
    let e = site.engine.as_str();
    let (
        preview,
        sample,
        file,
        width,
        height,
        score,
        md5,
        created,
        uploader,
        favs,
        size,
        ext,
        par,
        children,
        pools,
    ) = match e {
        "e621" if p["files"].is_object() => (
            &p["files"]["preview"]["jpg"],
            &p["files"]["sample"]["jpg"],
            &p["files"]["original"]["url"],
            &p["files"]["original"]["width"],
            &p["files"]["original"]["height"],
            &p["stats"]["score"]["total"],
            &p["files"]["meta"]["md5"],
            &p["created_at"],
            &p["uploader_name"],
            &p["stats"]["fav_count"],
            &p["files"]["meta"]["size"],
            &p["files"]["meta"]["ext"],
            &p["relationships"]["parent_id"],
            &p["has"]["children"],
            &p["pools"],
        ),
        "e621" => (
            &p["preview"]["url"],
            &p["sample"]["url"],
            &p["file"]["url"],
            &p["file"]["width"],
            &p["file"]["height"],
            &p["score"]["total"],
            &p["file"]["md5"],
            &p["created_at"],
            &p["uploader_name"],
            &p["fav_count"],
            &p["file"]["size"],
            &p["file"]["ext"],
            &p["relationships"]["parent_id"],
            &p["relationships"]["has_children"],
            &p["pools"],
        ),
        "danbooru" => (
            &p["preview_file_url"],
            &p["large_file_url"],
            fallback(&p["file_url"], &p["large_file_url"]),
            &p["image_width"],
            &p["image_height"],
            &p["score"],
            &p["md5"],
            &p["created_at"],
            &p["uploader_name"],
            &p["fav_count"],
            &p["file_size"],
            &p["file_ext"],
            &p["parent_id"],
            &p["has_children"],
            &Value::Null,
        ),
        "philomena" => (
            fallback(
                &p["representations"]["medium"],
                &p["representations"]["thumb"],
            ),
            fallback(
                &p["representations"]["large"],
                &p["representations"]["medium"],
            ),
            fallback(&p["view_url"], &p["representations"]["full"]),
            &p["width"],
            &p["height"],
            &p["score"],
            &Value::Null,
            &p["created_at"],
            &p["uploader"],
            &p["faves"],
            &p["size"],
            &p["format"],
            &Value::Null,
            &Value::Null,
            &Value::Null,
        ),
        "szurubooru" => (
            &p["thumbnailUrl"],
            &p["contentUrl"],
            &p["contentUrl"],
            &p["canvasWidth"],
            &p["canvasHeight"],
            &p["score"],
            &p["checksumMD5"],
            &p["creationTime"],
            &p["user"]["name"],
            &p["favoriteCount"],
            &p["fileSize"],
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &Value::Null,
        ),
        "sankaku" => (
            &p["preview_url"],
            &p["sample_url"],
            fallback(&p["file_url"], &p["sample_url"]),
            &p["width"],
            &p["height"],
            &p["total_score"],
            &p["md5"],
            &p["created_at"],
            &p["author"]["name"],
            &p["fav_count"],
            &p["file_size"],
            &Value::Null,
            &p["parent_id"],
            &p["has_children"],
            &Value::Null,
        ),
        _ => (
            &p["preview_url"],
            fallback(&p["sample_url"], &p["jpeg_url"]),
            fallback(&p["file_url"], fallback(&p["jpeg_url"], &p["sample_url"])),
            &p["width"],
            &p["height"],
            &p["score"],
            fallback(&p["md5"], &p["hash"]),
            fallback(&p["created_at"], fallback(&p["date"], &p["change"])),
            fallback(&p["author"], &p["owner"]),
            &p["fav_count"],
            &p["file_size"],
            &Value::Null,
            &p["parent_id"],
            &p["has_children"],
            &Value::Null,
        ),
    };
    let file = media(site, file)?;
    let mut preview = media(site, preview)?;
    if e == "gelbooru"
        && website(site) == "https://rule34.xxx"
        && matches!(
            extension(sample).as_str(),
            Some("jpg" | "jpeg" | "png" | "webp" | "avif" | "gif")
        )
    {
        preview = media(site, sample)?;
    }
    let pools = if let Some(pools) = pools.as_array() {
        json!(pools.iter().map(id).collect::<Result<Vec<_>>>()?)
    } else if matches!(e, "shimmie" | "philomena" | "szurubooru") {
        json!([])
    } else {
        Value::Null
    };
    let mut sources = Vec::new();
    if let Some(entries) = p["sources"].as_array() {
        for source in entries {
            let value = source
                .as_str()
                .ok_or_else(|| booru_http::remote("The site returned malformed source links."))?;
            if let Ok(url) = booru_http::url(value) {
                sources.push(json!(url.as_str()));
            }
        }
    }
    let mut post = json!({"remoteId":remote_id,"previewUrl":preview,"sampleUrl":media(site,sample)?,"fileUrl":file,"width":number(width),"height":number(height),"score":number(score),
 "rating":if e=="philomena"{Value::Null}else{fallback(&p["rating"],&p["safety"]).clone()},"md5":md5,"createdAt":timestamp(created),"uploader":uploader,"tags":tags(e,p)?,"sourceUrls":sources,
 "favCount":number(favs),"fileSize":number(size),"fileExt":if ext.is_null(){extension(&file)}else{ext.clone()},"parentId":parent(par)?,"hasChildren":boolean(children),"poolIds":pools,
 "favorited":fallback(fallback(&p["is_favorited"],&p["stats"]["is_favorited"]),&p["ownFavorite"]).as_bool(),"voted":fallback(fallback(&p["vote"],&p["stats"]["vote"]),&p["ownScore"]).as_i64().filter(|v|(-1..=1).contains(v))});
    // The length of a video in seconds, where the site gives one.
    post["duration"] = match e {
        "e621" => number(&p["duration"]),
        "danbooru" => number(&p["media_asset"]["duration"]),
        _ => Value::Null,
    };
    // Only where a search answer has the text: elsewhere its absence tells the app to ask for it.
    match e {
        "e621" => {
            post["description"] = json!(crate::post_text::dtext_to_markdown(
                p["description"].as_str(),
                &site.base
            ));
            post["commentCount"] =
                fallback(&p["comment_count"], &p["stats"]["comment_count"]).clone();
        }
        "philomena" => post["description"] = p["description"].clone(),
        _ => {}
    }
    Ok(post)
}
pub(super) fn entries<'a>(site: &Site, v: &'a Value) -> Result<Vec<&'a Value>> {
    let e = site.engine.as_str();
    let value = match e {
        // e621's API v1 wraps the list; v2 sends it bare, and instances update at their own pace.
        "e621" if v.get("posts").is_some() => &v["posts"],
        "moebooru" if v.get("posts").is_some() => &v["posts"],
        "philomena" => &v["images"],
        "szurubooru" => &v["results"],
        "gelbooru" if v.get("post").is_some() => &v["post"],
        _ => v,
    };
    if let Some(a) = value.as_array() {
        if a.len() > 100 {
            return Err(booru_http::remote(
                "The site returned more posts than requested.",
            ));
        }
        return Ok(a.iter().collect());
    }
    if value.is_object() && value.get("id").is_some() {
        return Ok(vec![value]);
    }
    if e == "gelbooru" && v.is_object() && v.get("@attributes").is_some() && v.get("post").is_none()
    {
        return Ok(vec![]);
    }
    Err(booru_http::remote(
        "The site returned an unexpected post list. Check its engine in Accounts.",
    ))
}
pub(super) const ID_RATE_SAMPLE_SPAN: i64 = 20_000;
