//! Finds visual copies: files of one media type and shape whose downscaled grayscale pixels
//! differ by at most `pixelThreshold`, or, at different sizes, as little as a site's preview
//! differs from its file. The gallery stacks each group into one tile, and the
//! duplicate policy (`duplicate_policy`) resolves the groups.

use crate::{
    db::Database,
    gallery_matches,
    library::iso_millis,
    media::{self, MediaKind},
    Error, Result,
};
use axum::{
    body::Bytes,
    extract::State,
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::sync::Mutex;

mod job;
mod signatures;
pub(crate) use {job::*, signatures::*};

const MAX_SIZE_NEIGHBOR_OFFSETS: usize = 12;
/// Average hashes of one picture at two sizes stay within a few bits; checked against the
/// signatures afterwards, so this only picks which pairs to compare first.
const MAX_NEAR_HASH_DISTANCE: u32 = 6;
/// Two copies of one clip last the same within this share of the longer one.
const MAX_DURATION_DIFFERENCE: f64 = 0.02;
const SMALL_GROUP_FULL_COMPARE_LIMIT: usize = 120;
const SIGNATURE_CONCURRENCY: usize = 4;
/// Two encodings of one picture stay within a few levels of gray per sample; an edit moves the
/// samples it touches by far more. 10 levels of 255.
const MAX_SAMPLE_DIFFERENCE: f64 = 10.0 / 255.0;

#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub media_type: Option<&'static str>,
    pub pixel_threshold: f64,
    pub sample_size: u32,
    pub video_frames: u32,
    pub max_comparisons: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            media_type: None,
            pixel_threshold: 0.0005,
            sample_size: 96,
            video_frames: 3,
            max_comparisons: 2000,
        }
    }
}

impl Options {
    fn parse(body: &Value) -> Result<Self> {
        let invalid = || Error::Invalid("Invalid duplicate scan options.".into());
        let body = body.as_object().ok_or_else(invalid)?;
        let mut options = Self::default();
        if let Some(value) = body.get("mediaType") {
            options.media_type = match value.as_str() {
                Some("ALL") => None,
                Some("IMAGE") => Some("IMAGE"),
                Some("VIDEO") => Some("VIDEO"),
                _ => return Err(invalid()),
            };
        }
        if let Some(value) = body.get("pixelThreshold") {
            options.pixel_threshold = value
                .as_f64()
                .filter(|v| (0.0..=1.0).contains(v))
                .ok_or_else(invalid)?;
        }
        let integer = |key: &str, range: std::ops::RangeInclusive<u64>| -> Result<Option<u64>> {
            body.get(key)
                .map(|value| {
                    value
                        .as_u64()
                        .filter(|v| range.contains(v))
                        .ok_or_else(invalid)
                })
                .transpose()
        };
        if let Some(value) = integer("sampleSize", 8..=256)? {
            options.sample_size = value as u32;
        }
        if let Some(value) = integer("videoFrames", 1..=8)? {
            options.video_frames = value as u32;
        }
        if let Some(value) = integer("maxComparisons", 1..=100_000)? {
            options.max_comparisons = value;
        }
        Ok(options)
    }
}

/// Scans the active library. `report` receives progress; `cancel` stops between files.
pub(crate) async fn find(
    db: &Database,
    options: &Options,
    report: impl Fn(Value),
    cancel: &AtomicBool,
) -> Result<Value> {
    let media_type = options.media_type;
    let (stamp, total_files, eligible_files, size_groups) = db
        .call(move |c| {
            let stamp = library_stamp(c)?;
            let media = if media_type.is_some() { " AND f.media_type = ?1" } else { "" };
            // A trashed file is on its way out: it neither stacks with a live copy nor stays
            // in place of one.
            let eligible = format!("f.folder_id IN (SELECT id FROM library_folders) AND f.location_type = 'LOCAL'
                AND f.sha256 NOT IN (SELECT sha256 FROM trash){media}
                AND f.width IS NOT NULL AND f.width != 0 AND f.height IS NOT NULL AND f.height != 0 AND f.size_bytes > 0");
            let total: i64 = c.query_row("SELECT COUNT(*) FROM files f WHERE f.folder_id IN (SELECT id FROM library_folders)", [], |r| r.get(0))?;
            let params = rusqlite::params_from_iter(media_type);
            let count: i64 = c.query_row(&format!("SELECT COUNT(*) FROM files f WHERE {eligible}"), params, |r| r.get(0))?;
            let mut statement = c.prepare(&format!(
                "SELECT f.media_type, f.width, f.height, COUNT(*) FROM files f WHERE {eligible}
                 GROUP BY f.media_type, f.width, f.height"))?;
            let sizes = statement
                .query_map(rusqlite::params_from_iter(media_type), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((stamp, total, count, shape_groups(sizes)))
        })
        .await?;

    let mut groups: Vec<Value> = Vec::new();
    let (mut comparisons, mut compared_files, mut skipped) = (0u64, 0usize, 0usize);
    report(progress(
        "preparing",
        0,
        eligible_files,
        0,
        0,
        0,
        format!(
            "Found {eligible_files} eligible files in {} size groups",
            size_groups.len()
        ),
    ));

    for (index, (kind, members)) in size_groups.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) || comparisons >= options.max_comparisons {
            break;
        }
        let key = format!("{kind}:{}x{}", members[0].0, members[0].1);
        let shapes = json!(members
            .iter()
            .map(|(w, h)| format!("{w}x{h}"))
            .collect::<Vec<_>>())
        .to_string();
        let (kind, sample) = (kind.clone(), options.sample_size);
        let (files, cached) = db
            .call(move |c| {
                let mut statement = c.prepare(
                    "SELECT f.*, folders.path AS folder_path,
                       (SELECT json_group_array(provider) FROM favorite_items fav WHERE fav.user_id = folders.user_id AND fav.file_path = f.path) AS favorite_providers
                     FROM files f JOIN library_folders folders ON folders.id = f.folder_id
                     WHERE f.media_type = ?1 AND f.width || 'x' || f.height IN (SELECT value FROM json_each(?2))
                       AND f.size_bytes > 0 AND f.location_type = 'LOCAL'
                       AND f.sha256 NOT IN (SELECT sha256 FROM trash)
                     ORDER BY f.size_bytes, f.path")?;
                let mut files = statement
                    .query_map(params![kind, shapes], |row| {
                        let thumb: Option<String> = row.get("thumb_path")?;
                        let summary = json!({
                            "id": row.get::<_, String>("id")?, "folderId": row.get::<_, String>("folder_id")?,
                            "path": row.get::<_, String>("path")?, "mtime": row.get::<_, String>("mtime")?,
                            "mediaType": row.get::<_, String>("media_type")?, "sizeBytes": row.get::<_, i64>("size_bytes")?,
                            "width": row.get::<_, Option<i64>>("width")?, "height": row.get::<_, Option<i64>>("height")?,
                            "durationMs": row.get::<_, Option<i64>>("duration_ms")?,
                            "thumbUrl": thumb.as_deref().and_then(|t| Path::new(t).file_name()).map(|n| format!("/thumbnails/{}", n.to_string_lossy())),
                            "favoriteProviders": serde_json::from_str::<Value>(&row.get::<_, String>("favorite_providers")?)
                                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
                        });
                        Ok(Candidate {
                            id: row.get("id")?,
                            folder: row.get("folder_path")?,
                            sha256: row.get("sha256")?,
                            kind: if row.get::<_, String>("media_type")? == "VIDEO" { MediaKind::Video } else { MediaKind::Image },
                            size: row.get("size_bytes")?,
                            path: row.get("path")?,
                            duration_ms: row.get("duration_ms")?,
                            width: row.get("width")?,
                            height: row.get("height")?,
                            phash: row.get("phash")?,
                            summary,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut cached = HashMap::new();
                let mut lookup = c.prepare("SELECT kind, data, source_hash FROM file_signatures WHERE file_id = ?1 AND sample_size = ?2")?;
                for file in &files {
                    if let Some((kind, data, hash)) = lookup
                        .query_row(params![file.id, sample], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, String>(2)?)))
                        .optional()?
                    {
                        if hash == file.sha256 {
                            if let Some(signature) = Signature::decode(&kind, &data) {
                                cached.insert(file.id.clone(), signature);
                            }
                        }
                    }
                }
                let mut summaries: Vec<Value> = files.iter().map(|f| f.summary.clone()).collect();
                crate::source_store::attach_runs(c, &mut summaries)?;
                for (file, summary) in files.iter_mut().zip(summaries) {
                    file.summary = summary;
                }
                Ok((files, cached))
            })
            .await?;
        let mut signatures = cached;
        let missing: Vec<Candidate> = files
            .iter()
            .filter(|f| !signatures.contains_key(&f.id))
            .cloned()
            .collect();
        report(progress(
            "signature",
            compared_files,
            eligible_files,
            comparisons,
            groups.len(),
            skipped,
            format!(
                "Group {}/{}: {} cached, computing {} signatures",
                index + 1,
                size_groups.len(),
                signatures.len(),
                missing.len()
            ),
        ));
        let mut built = futures_util::stream::iter(missing)
            .map(|file| async move {
                let signature = if cancel.load(Ordering::Relaxed) {
                    None
                } else {
                    build_signature(db, &file, options).await
                };
                (file, signature)
            })
            .buffer_unordered(SIGNATURE_CONCURRENCY);
        let mut fresh = Vec::new();
        while let Some((file, signature)) = built.next().await {
            let Some(signature) = signature else {
                if !cancel.load(Ordering::Relaxed) {
                    skipped += 1;
                }
                continue;
            };
            fresh.push((
                file.id.clone(),
                file.sha256.clone(),
                signature.kind(),
                signature.encode(),
            ));
            signatures.insert(file.id, signature);
        }
        drop(built);
        if !fresh.is_empty() {
            save_signatures(db, sample, fresh).await?;
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let candidates: Vec<&Candidate> = files
            .iter()
            .filter(|f| signatures.contains_key(&f.id))
            .collect();
        if candidates.len() < 2 {
            continue;
        }
        let remaining = options.max_comparisons - comparisons;
        let budget = (remaining / (size_groups.len() - index) as u64).max(1);
        let pairs = pairs_to_compare(&candidates, budget);
        if pairs.is_empty() {
            continue;
        }
        compared_files += candidates.len();
        report(progress(
            "comparing",
            compared_files,
            eligible_files,
            comparisons,
            groups.len(),
            skipped,
            format!(
                "Group {}/{}: comparing {} files",
                index + 1,
                size_groups.len(),
                candidates.len()
            ),
        ));
        let mut parent: Vec<usize> = (0..candidates.len()).collect();
        for (i, j) in pairs {
            if comparisons >= options.max_comparisons {
                break;
            }
            comparisons += 1;
            let (a, b) = (candidates[i], candidates[j]);
            let (left, right) = (&signatures[&a.id], &signatures[&b.id]);
            if same_file_picture((a, left), (b, right), options.pixel_threshold) {
                let (a, b) = (find_root(&mut parent, i), find_root(&mut parent, j));
                parent[b] = a;
            }
        }
        let mut buckets: Vec<(usize, Vec<Value>)> = Vec::new();
        for (i, file) in candidates.iter().enumerate() {
            let root = find_root(&mut parent, i);
            match buckets.iter_mut().find(|(r, _)| *r == root) {
                Some((_, bucket)) => bucket.push(file.summary.clone()),
                None => buckets.push((root, vec![file.summary.clone()])),
            }
        }
        // One shape group holds many sets of copies, and the duplicate policy acts on each key as
        // one set, so a set's key names its first file too.
        for (_, bucket) in buckets.into_iter().filter(|(_, b)| b.len() >= 2) {
            let first = bucket[0]["id"].as_str().unwrap_or_default();
            groups.push(json!({"key": format!("{key}:{first}"), "files": bucket}));
        }
    }

    Ok(json!({
        "groups": groups,
        "libraryStamp": stamp,
        "stats": {"totalFiles": total_files, "eligibleFiles": eligible_files, "comparedFiles": compared_files,
            "comparisons": comparisons, "skippedNoSignature": skipped, "pixelThreshold": options.pixel_threshold}
    }))
}

#[cfg(test)]
mod tests;
