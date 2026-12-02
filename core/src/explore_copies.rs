//! Which Explore posts show a picture another loaded post already shows, so the grid stacks them.

use crate::{
    booru_http::Transport,
    boorus::{self, Site},
    cache,
    db::Database,
    explore,
    gallery_matches::{
        self, Post, MAX_HASH_DISTANCE, MAX_RATIO_DIFFERENCE, SIGNATURE_SIZE, SKIPPED_EXTENSIONS,
    },
    Error, Result,
};
use axum::{body::Bytes, extract::State, Json};
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};

const MAX_POSTS: usize = 100;
const MAX_EARLIER_POSTS: usize = 5000;
/// A loaded post takes about 400 bytes of the request, so the most posts take about 2 MB: far
/// above the app's usual limit for a request.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const CONCURRENCY: usize = 8;
/// The page is held back while its pictures are compared, so that no tile moves afterwards.
const BUDGET: Duration = Duration::from_millis(2500);
const HASH_LENGTH: usize = 16;

#[derive(serde::Deserialize)]
struct Request {
    posts: Vec<Post>,
    #[serde(default)]
    earlier: Vec<Post>,
}

pub(crate) async fn route(State(db): State<Database>, body: Bytes) -> Result<Json<Value>> {
    let request = serde_json::from_slice::<Request>(&body)
        .ok()
        .filter(|r| {
            r.posts.len() <= MAX_POSTS
                && r.earlier.len() <= MAX_EARLIER_POSTS
                && r.posts.iter().chain(&r.earlier).all(Post::valid)
        })
        .ok_or_else(|| Error::Invalid("Invalid copies request".into()))?;
    let copies = copies(
        &db,
        &Transport::default(),
        request.posts,
        request.earlier,
        BUDGET,
    )
    .await?;
    Ok(Json(json!({ "copies": copies })))
}

struct Candidate {
    key: String,
    site: String,
    raw: String,
    uploader: Option<String>,
    width: i64,
    height: i64,
    file_ext: Option<String>,
}

/// Whether two posts can be copies at all: the same shape, and not two posts of one uploader on one
/// site, who posts variants of a picture on purpose.
fn comparable(a: &Candidate, b: &Candidate) -> bool {
    let one_uploader = match (&a.uploader, &b.uploader) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        _ => true,
    };
    if a.key == b.key || (a.site == b.site && one_uploader) {
        return false;
    }
    let ratio = (a.width as f64 / a.height as f64) / (b.width as f64 / b.height as f64);
    (ratio - 1.0).abs() <= MAX_RATIO_DIFFERENCE
}

/// A picture's average hash and samples, kept so a post loaded earlier is not downloaded again
/// for every later page.
async fn look(
    db: &Database,
    t: &Transport,
    site: Option<&Site>,
    candidate: &Candidate,
) -> Option<(String, Vec<u8>)> {
    let key = format!("look:{}:{}", candidate.site, candidate.raw);
    let samples = (SIGNATURE_SIZE * SIGNATURE_SIZE) as usize;
    match cache::get(db, &key).await {
        Ok(Some(entry)) if entry.bytes.len() == HASH_LENGTH + samples => {
            let (hash, signature) = entry.bytes.split_at(HASH_LENGTH);
            if let Ok(hash) = std::str::from_utf8(hash) {
                return Some((hash.to_owned(), signature.to_vec()));
            }
        }
        Ok(_) => {}
        Err(error) => eprintln!("[developer] Cannot read a kept picture comparison: {error}"),
    }
    let post = Post {
        key: candidate.key.clone(),
        match_preview_url: String::new(),
        width: Some(candidate.width),
        height: Some(candidate.height),
        file_ext: candidate.file_ext.clone(),
        uploader: None,
    };
    let remote = gallery_matches::prepare(t, site, post, candidate.raw.clone()).await?;
    let signature = remote.signature?;
    if remote.hash.len() == HASH_LENGTH && signature.len() == samples {
        let bytes = [remote.hash.as_bytes(), &signature].concat();
        if let Err(error) = cache::put(db, &key, "look", "application/octet-stream", &bytes).await {
            eprintln!("[developer] Cannot keep a picture comparison: {error}");
        }
    }
    Some((remote.hash, signature))
}

/// Pairs `[post, other]` of keys: `post` is one of `posts` and shows the picture of `other`, which
/// is in `earlier` or before it in `posts`. A post with an unsigned preview link, without a size,
/// animated, or whose picture is not read within `budget` is in no pair.
async fn copies(
    db: &Database,
    t: &Transport,
    posts: Vec<Post>,
    earlier: Vec<Post>,
    budget: Duration,
) -> Result<Vec<[String; 2]>> {
    let key = explore::media_key(db).await?;
    let candidate = |post: Post| {
        let (site, raw) = explore::verified_media(&key, &post.match_preview_url)?;
        let ext = post.file_ext.as_deref().unwrap_or("").to_lowercase();
        if SKIPPED_EXTENSIONS.contains(&ext.as_str()) {
            return None;
        }
        Some(Candidate {
            key: post.key,
            site,
            raw,
            uploader: post.uploader,
            width: post.width?,
            height: post.height?,
            file_ext: post.file_ext,
        })
    };
    let posts: Vec<Candidate> = posts.into_iter().filter_map(candidate).collect();
    let earlier: Vec<Candidate> = earlier.into_iter().filter_map(candidate).collect();
    let new = posts.iter().filter(|one| {
        posts
            .iter()
            .chain(&earlier)
            .any(|other| comparable(one, other))
    });
    let shown = earlier
        .iter()
        .filter(|one| posts.iter().any(|post| comparable(one, post)));
    let wanted: Vec<&Candidate> = new.chain(shown).collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut sites: HashMap<String, Option<Site>> = HashMap::new();
    for one in &wanted {
        if !sites.contains_key(&one.site) {
            sites.insert(one.site.clone(), boorus::site(db, one.site.clone()).await?);
        }
    }
    let total = wanted.len();
    let reads: Vec<_> = wanted
        .into_iter()
        .map(|one| {
            let site = sites[&one.site].as_ref();
            async move { Some((one.key.as_str(), look(db, t, site, one).await?)) }
        })
        .collect();
    let looks: HashMap<&str, (String, Vec<u8>)> = stream::iter(reads)
        .buffer_unordered(CONCURRENCY)
        .take_until(tokio::time::sleep(budget))
        .filter_map(|found| async { found })
        .collect()
        .await;
    if looks.len() < total {
        eprintln!(
            "[developer] Explore compared {} of {total} pictures to find copies. The others failed to load or ran out of time, so their copies are not stacked.",
            looks.len()
        );
    }
    let mut pairs = Vec::new();
    for (index, post) in posts.iter().enumerate() {
        let Some((hash, signature)) = looks.get(post.key.as_str()) else {
            continue;
        };
        for other in earlier.iter().chain(&posts[..index]) {
            let same = comparable(post, other)
                && looks.get(other.key.as_str()).is_some_and(|(h, s)| {
                    gallery_matches::hash_distance(hash, h) <= MAX_HASH_DISTANCE
                        && gallery_matches::same_picture(signature, s)
                });
            if same {
                pairs.push([post.key.clone(), other.key.clone()]);
            }
        }
    }
    Ok(pairs)
}

#[cfg(test)]
mod tests;
