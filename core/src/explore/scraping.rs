//! Reading posts and tags from the HTML pages of sites without an API.

use super::*;

pub(super) fn selector(raw: &str) -> Selector {
    Selector::parse(raw).expect("static selector")
}
pub(super) fn challenge(html: &str) -> Result<()> {
    let marker = [
        "cf-chl-",
        "Just a moment",
        "Checking your browser",
        "cf-turnstile",
    ]
    .into_iter()
    .find(|s| html.contains(s));
    if let Some(marker) = marker {
        eprintln!(
            "[developer] a FurAffinity page was taken for Cloudflare's check: it contains {marker} and is {} characters long",
            html.len()
        );
        return Err(booru_http::captcha());
    }
    Ok(())
}
pub(super) fn fa_tags(raw: Option<&str>) -> Vec<Value> {
    let mut tags: HashMap<String, String> = HashMap::new();
    for token in raw.unwrap_or("").split_whitespace() {
        let (raw, c) = if let Some(s) = token.strip_prefix("u_") {
            (s.trim_start_matches('_'), "artist")
        } else if let Some(s) = token.strip_prefix("s_") {
            (s, "species")
        } else if let Some(s) = token
            .strip_prefix("c_")
            .or_else(|| token.strip_prefix("t_"))
        {
            (s, "meta")
        } else {
            (token, "general")
        };
        if ["all", "unspecified_any"].contains(&raw) {
            continue;
        }
        let name = crate::tags::normalize(raw);
        if name.is_empty() {
            continue;
        }
        let priority = |c: &str| match c {
            "artist" => 3,
            "species" => 2,
            "meta" => 1,
            _ => 0,
        };
        if tags
            .get(&name)
            .is_none_or(|old| priority(c) > priority(old))
        {
            tags.insert(name, c.to_owned());
        }
    }
    let mut tags: Vec<_> = tags
        .into_iter()
        .map(|(tag, category)| json!({"tag":tag,"category":category}))
        .collect();
    tags.sort_by(|a, b| a["tag"].as_str().cmp(&b["tag"].as_str()));
    tags
}
pub(super) fn fa_url(raw: Option<&str>) -> Result<Value> {
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return Ok(Value::Null);
    };
    let raw = if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.into()
    };
    let mut url = booru_http::url(&raw)
        .map_err(|_| booru_http::remote("FurAffinity returned an invalid media address."))?;
    if !url
        .host_str()
        .is_some_and(|h| h == "furaffinity.net" || h.ends_with(".furaffinity.net"))
    {
        return Err(booru_http::remote(
            "FurAffinity returned media from an unexpected address.",
        ));
    }
    url.set_scheme("https").unwrap();
    Ok(json!(url.as_str()))
}
pub(crate) fn fa_listing(_site: &Site, html: &str) -> Result<Vec<Value>> {
    fa_list(html, "#pageid-browse")
}
pub(crate) fn fa_list(html: &str, container: &str) -> Result<Vec<Value>> {
    challenge(html)?;
    let doc = Html::parse_document(html);
    if doc.select(&selector(container)).next().is_none() {
        return Err(booru_http::remote(
            "FurAffinity did not return the requested list. Save a fresh session in Accounts and retry.",
        ));
    }
    let mut posts = Vec::new();
    for figure in doc.select(&selector("figure[id^='sid-']")) {
        let id = booru_engines::id(&json!(figure
            .value()
            .attr("id")
            .unwrap()
            .trim_start_matches("sid-")))?;
        let image = figure.select(&selector("img")).next().ok_or_else(|| {
            booru_http::remote("FurAffinity returned a post without a thumbnail.")
        })?;
        let url = fa_url(image.value().attr("src"))?;
        let artist = figure
            .select(&selector("a[href^='/user/']"))
            .next()
            .and_then(|a| a.value().attr("href"))
            .map(|s| {
                s.trim_start_matches("/user/")
                    .trim_end_matches('/')
                    .to_owned()
            });
        let dimension = |key| {
            image
                .value()
                .attr(key)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| *n > 0)
        };
        let rating = figure.value().classes().find_map(|c| {
            c.strip_prefix("r-")
                .filter(|s| ["general", "mature", "adult"].contains(s))
        });
        posts.push(json!({"remoteId":id,"previewUrl":url,"sampleUrl":url,"fileUrl":null,"width":dimension("data-width"),"height":dimension("data-height"),"score":null,"rating":rating,"md5":null,"createdAt":null,"tags":fa_tags(image.value().attr("data-tags")),"favCount":null,"uploader":artist,"fileExt":null,"fileSize":null,"favorited":null,"voted":null,"parentId":null,"hasChildren":false,"poolIds":[]}));
        if posts.len() > 100 {
            return Err(booru_http::remote("FurAffinity returned too many posts."));
        }
    }
    Ok(posts)
}
pub(crate) fn fa_submission(_site: &Site, id: &str, html: &str) -> Result<Value> {
    challenge(html)?;
    let doc = Html::parse_document(html);
    let media=doc.select(&selector("#submissionImg, #flash_embed")).next().ok_or_else(||booru_http::remote("FurAffinity did not return a viewable submission. Open the original post to check availability."))?;
    let file = fa_url(
        media
            .value()
            .attr("data-fullview-src")
            .or_else(|| media.value().attr("data"))
            .or_else(|| media.value().attr("src")),
    )?;
    let text = |s: &str| {
        doc.select(&selector(s))
            .next()
            .map(|e| e.text().collect::<Vec<_>>().join(" ").trim().to_owned())
    };
    Ok(
        json!({"remoteId":id,"previewUrl":file,"sampleUrl":file,"fileUrl":file,"width":null,"height":null,"score":null,"rating":null,"md5":null,"createdAt":null,"tags":fa_tags(media.value().attr("data-tags")),"favCount":null,"uploader":null,"fileExt":null,"fileSize":null,"favorited":null,"voted":null,"parentId":null,"hasChildren":false,"poolIds":[],"title":text(".submission-title h2"),"description":text(".submission-description-text")}),
    )
}
pub(super) fn gel_tags(html: &str) -> Result<Value> {
    let doc = Html::parse_document(html);
    let mut tags = Vec::new();
    for item in doc.select(&selector("li[class*='tag-type-']")) {
        let category = item
            .value()
            .classes()
            .find_map(|c| c.strip_prefix("tag-type-"))
            .unwrap_or("general");
        let category = if category == "metadata" {
            "meta"
        } else {
            category
        };
        let tag = item.select(&selector("a[href*='search=']")).find_map(|a| {
            let base = Url::parse("https://example.com").unwrap();
            let url = base.join(a.value().attr("href")?).ok()?;
            let (_, name) = url.query_pairs().find(|(k, _)| k == "search")?;
            Some(crate::tags::normalize(&name))
        });
        if let Some(tag) = tag {
            tags.push(json!({"tag":tag,"category":category}));
        }
    }
    if tags.is_empty() {
        return Err(booru_http::remote("The site did not expose tag categories. The listing's tags are still available; try again later."));
    }
    Ok(json!(tags))
}
