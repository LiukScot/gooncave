use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::Value;
use tokio::{io::AsyncWriteExt, process::Command};

use crate::{Error, Result};

mod frames;
pub use frames::average_hash;
mod probe;
pub use probe::{content_matches, probe};
mod sound;
mod thumbnails;
pub use thumbnails::thumbnail;
pub(crate) use {frames::*, probe::*, sound::*, thumbnails::*};

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "avif",
];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "avi", "mkv", "webm", "wmv", "flv", "m4v"];
/// Videos AVFoundation, which reads them on iPhone, does not open.
const AVFOUNDATION_UNREADABLE: &[&str] = &["webm", "mkv", "avi", "wmv", "flv"];
// Same limit as the reference scanner: one unreadable file must not stall a scan.
pub(crate) const TOOL_TIMEOUT: Duration = Duration::from_secs(30);
pub const THUMB_BOX: u32 = 400;
/// Narrowest width/height kept whole; the grid crops anything narrower to 1:2.
const THUMB_TALLEST_RATIO: f64 = 0.5;
/// Frames kept in an animated thumbnail; a tile only needs enough to read as moving.
pub const ANIMATED_THUMB_MAX_FRAMES: u32 = 120;
pub(crate) const CROPPED_THUMB_SUFFIX: &str = "-crop.jpg";
pub(crate) const LEGACY_ANIMATED_THUMB_SUFFIX: &str = "-animated.webp";
pub(crate) const MOTION_POSTER_SUFFIX: &str = "-motion.jpg";

pub(crate) fn motion_thumbnail_name(poster: &str) -> Option<String> {
    poster
        .strip_suffix(MOTION_POSTER_SUFFIX)
        .map(|prefix| format!("{prefix}-motion.{}", motion_extension()))
}

pub(crate) fn cached_motion_name(poster: &str) -> Option<String> {
    motion_thumbnail_name(poster).or_else(|| {
        poster
            .ends_with(".jpg")
            .then(|| format!("{poster}-motion.{}", motion_extension()))
    })
}
pub(crate) fn motion_extension() -> &'static str {
    if crate::decoder::get().is_some() {
        "mp4"
    } else {
        "webm"
    }
}

/// A video frame from the middle, made before [`PICKED_THUMB_SUFFIX`]. A plain `.jpg` video tile is
/// a clip too short to seek, or one made 1 s in before either rule.
pub(crate) const MIDDLE_THUMB_SUFFIX: &str = "-middle.jpg";
/// A video frame picked by [`thumbnail_frame`].
pub(crate) const PICKED_THUMB_SUFFIX: &str = "-picked.jpg";

/// How recent the rule behind a video thumbnail's name is: a newer rule's thumbnail replaces an
/// older one, never the reverse.
pub(crate) fn video_thumbnail_rule(name: &str) -> u8 {
    if name.ends_with(PICKED_THUMB_SUFFIX) {
        2
    } else if name.ends_with(MIDDLE_THUMB_SUFFIX) {
        1
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "IMAGE",
            Self::Video => "VIDEO",
        }
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
}

pub fn detect_kind(path: &Path) -> Option<MediaKind> {
    let extension = extension(path)?;
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        Some(MediaKind::Image)
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// The lowercase extensions of the videos this device cannot read a frame of.
pub(crate) fn unreadable_extensions() -> &'static [&'static str] {
    if crate::decoder::get().is_some() {
        AVFOUNDATION_UNREADABLE
    } else {
        &[]
    }
}

/// Whether this device cannot read a frame of the file because of its format.
pub(crate) fn unreadable(path: &Path) -> bool {
    extension(path).is_some_and(|extension| unreadable_extensions().contains(&extension.as_str()))
}

pub fn is_gif(path: &Path) -> bool {
    extension(path).as_deref() == Some("gif")
}

/// Height of a cropped strip thumbnail.
pub fn thumb_tallest() -> u32 {
    (f64::from(THUMB_BOX) / THUMB_TALLEST_RATIO) as u32
}

pub fn is_strip(width: Option<i64>, height: Option<i64>) -> bool {
    matches!((width, height), (Some(width), Some(height)) if height > 0 && (width as f64) / (height as f64) < THUMB_TALLEST_RATIO)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Probe {
    pub width: Option<i64>,
    pub height: Option<i64>,
    /// Videos and animated GIFs only.
    pub duration_ms: Option<i64>,
    /// Whether the file has a sound track.
    pub audio: bool,
}

#[cfg(test)]
mod tests;
