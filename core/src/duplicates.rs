//! Finds visual copies: files of one media type and shape whose downscaled grayscale pixels
//! differ as little as two encodings of one picture do (at least `pixelThreshold` on average, with
//! no single sample far off), or, at different sizes, as little as a site's preview differs from
//! its file. The gallery stacks each group into one tile, and the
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
mod scan;
mod signatures;
use scan::*;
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

/// Where the setting that lets a scan read thumbnails is kept, as `{"enabled": bool}`.
pub(crate) const THUMBNAILS_KEY: &str = "duplicates.thumbnails";

/// Whether scans read the thumbnail of a picture whose original is not on this device.
pub(crate) fn uses_thumbnails(c: &Connection) -> Result<bool> {
    Ok(crate::db::read_setting(c, THUMBNAILS_KEY, &json!({"enabled": false}))?["enabled"] == true)
}

/// The files a scan reads, as SQL over `files f`: originals on this device, and with
/// `thumbnails`, pictures known only from sync, through their thumbnail. A video's thumbnail is
/// one frame, too little to tell two clips apart.
pub(super) fn readable(thumbnails: bool) -> &'static str {
    if thumbnails {
        "(f.location_type = 'LOCAL' OR (f.location_type = 'REMOTE' AND f.media_type = 'IMAGE' AND f.thumb_path IS NOT NULL))"
    } else {
        "f.location_type = 'LOCAL'"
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
    let library = db.background_read(move |c| eligible(c, media_type)).await?;
    let (eligible_files, size_groups) = (library.eligible, &library.groups);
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
        let (kind, sample, thumbnails) = (kind.clone(), options.sample_size, library.thumbnails);
        let (files, mut signatures) = db
            .background_read(move |c| shape_files(c, &kind, &shapes, sample, thumbnails))
            .await?;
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
        skipped += fill_signatures(db, missing, options, cancel, &mut signatures).await?;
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
        // One shape group holds many sets of copies, and the duplicate policy acts on each key as
        // one set, so a set's key names its first file too.
        for set in copy_sets(&candidates, &signatures, pairs, options, &mut comparisons) {
            let first = set[0]["id"].as_str().unwrap_or_default();
            groups.push(json!({"key": format!("{key}:{first}"), "files": set}));
        }
    }

    Ok(json!({
        "groups": groups,
        "libraryStamp": library.stamp,
        "stats": {"totalFiles": library.total, "eligibleFiles": eligible_files, "comparedFiles": compared_files,
            "comparisons": comparisons, "skippedNoSignature": skipped, "pixelThreshold": options.pixel_threshold}
    }))
}

#[cfg(test)]
mod tests;
