//! Keeping the best copy of each picture, video and GIF. A post that shows a library file at a
//! higher resolution, or at the same resolution with less compression, replaces the library file
//! in place: its tags, stars, read marks, favorites and Library place move to the new file, and the
//! old file goes to the trash. A video or a GIF is replaced only by one of its own format, with the
//! same length, frames and sound. See `adr/0008-best-quality-replacements.md`.

use crate::{
    booru_engines as engines,
    booru_favorites::provider,
    booru_http::Transport,
    boorus::{self, Site},
    db::{read_setting, Database, OWNER_ID},
    duplicates, favorite_library, gallery_matches,
    library::NOW,
    media::{self, MediaKind},
    source_store, Result,
};
use axum::{extract::State, routing::get, Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) const SETTING_KEY: &str = "extra.keepBestQuality";
/// How long the worker rests once nothing is left to compare, before it looks for new posts.
const PERIOD: Duration = Duration::from_secs(30 * 60);
/// Files read per round, which bounds the memory of one round; rounds follow each other.
const BATCH: usize = 50;
/// The shortest time between two comparisons, so a site gets at most one request a second
/// from this worker.
#[cfg(not(test))]
const GAP: Duration = Duration::from_secs(1);
#[cfg(test)]
const GAP: Duration = Duration::ZERO;
/// When a comparison that failed is tried again, as a SQLite date modifier.
const RETRY_FAILED: &str = "-1 day";
/// When a post found by tagging is compared again, in case its site replaced the file with a
/// better one. Favorites need no such delay: their sync reads every post (see [`assess`]).
const RECHECK_FOUND: &str = "-90 days";
/// Files read at once while looking for a batch.
const PAGE: i64 = 500;

/// What the worker is doing, for the progress panel in Extra.
struct Live {
    /// `idle`, `waiting` for the app to be quiet, or `checking` a post.
    state: &'static str,
    /// Milliseconds since 1970 when the worker looks for new posts, while `idle` with nothing
    /// left to compare.
    next_round_at: Option<u64>,
    /// The last catch-up left videos or GIFs for Wi-Fi.
    waiting_wifi: bool,
}

/// Starts a round at once, when the person turns the option on.
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub(crate) fn wake() {
    WAKE.notify_one();
}

const IDLE: Live = Live {
    state: "idle",
    next_round_at: None,
    waiting_wifi: false,
};

fn live_state() -> &'static Mutex<Live> {
    // Each test has its own, so tests running side by side do not read each other's rounds.
    #[cfg(test)]
    {
        thread_local!(static LIVE: &'static Mutex<Live> = Box::leak(Box::new(Mutex::new(IDLE))));
        LIVE.with(|live| *live)
    }
    #[cfg(not(test))]
    {
        static LIVE: Mutex<Live> = Mutex::new(IDLE);
        &LIVE
    }
}

fn live(change: impl FnOnce(&mut Live)) {
    change(
        &mut live_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    );
}

/// Whether the network costs nothing per byte: unset where any network will do, as on
/// desktop. The iPhone sets it from what iOS says about its network (see [`network_changed`]).
fn unmetered() -> &'static OnceLock<AtomicBool> {
    // Each test has its own, so one that turns Wi-Fi off does not hold back the others.
    #[cfg(test)]
    {
        thread_local!(static UNMETERED: &'static OnceLock<AtomicBool> = Box::leak(Box::default()));
        UNMETERED.with(|unmetered| *unmetered)
    }
    #[cfg(not(test))]
    {
        static UNMETERED: OnceLock<AtomicBool> = OnceLock::new();
        &UNMETERED
    }
}

/// Tells the worker whether the device is on a network that costs nothing per byte: Wi-Fi or a
/// cable that is not a phone's hotspot, outside Low Data Mode. Once called, videos and GIFs wait
/// for such a network.
pub(crate) fn network_changed(unmetered_now: bool) {
    unmetered()
        .get_or_init(|| AtomicBool::new(unmetered_now))
        .store(unmetered_now, Ordering::Relaxed);
}

/// Whether the network costs nothing per byte, as far as this device knows.
pub(crate) fn on_unmetered() -> bool {
    unmetered()
        .get()
        .is_none_or(|unmetered| unmetered.load(Ordering::Relaxed))
}

/// What a file's extension says about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Format {
    Lossy,
    Lossless,
    Mp4,
    WebM,
    Gif,
    /// A video in a format no site serves.
    OtherClip,
    /// Neither a picture nor a video the library reads, such as a Flash file or a zip of frames.
    Unsupported,
    /// A file known only from sync has no extension in its path.
    Unknown,
}

impl Format {
    fn of(extension: &str) -> Self {
        let extension = extension.to_ascii_lowercase();
        match extension.as_str() {
            "" => Self::Unknown,
            "png" => Self::Lossless,
            "mp4" | "m4v" => Self::Mp4,
            "webm" => Self::WebM,
            "gif" => Self::Gif,
            _ => match media::detect_kind(&Path::new("file").with_extension(&extension)) {
                Some(MediaKind::Image) => Self::Lossy,
                Some(MediaKind::Video) => Self::OtherClip,
                None => Self::Unsupported,
            },
        }
    }

    /// A video or a GIF: it has frames over time.
    fn clip(self) -> bool {
        matches!(self, Self::Mp4 | Self::WebM | Self::Gif | Self::OtherClip)
    }

    /// How the file is read: a GIF is a picture with frames.
    fn kind(self) -> MediaKind {
        match self {
            Self::Mp4 | Self::WebM | Self::OtherClip => MediaKind::Video,
            _ => MediaKind::Image,
        }
    }

    /// Its word in [`stamp`]; pictures keep the words they had before videos were compared.
    fn word(self) -> &'static str {
        match self {
            Self::Lossy | Self::Unknown => "lossy",
            Self::Lossless => "lossless",
            Self::Mp4 => "mp4",
            Self::WebM => "webm",
            Self::Gif => "gif",
            Self::OtherClip => "clip",
            Self::Unsupported => "other",
        }
    }

    /// Whether `self` may replace `other`: any picture format replaces another, but a video or a
    /// GIF only one of its own format. An unknown format is left to the device that has the file.
    /// A file the library cannot read replaces nothing.
    fn replaces(self, other: Self) -> bool {
        if self == Self::Unsupported || other == Self::Unsupported {
            return false;
        }
        !(self.clip() || other.clip())
            || self == other
            || Self::Unknown == self
            || Self::Unknown == other
    }
}

/// What decides which of two copies of a file is better, and whether they can be one clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quality {
    pub(crate) width: i64,
    pub(crate) height: i64,
    pub(crate) format: Format,
    /// `None` when a site does not say how large its file is.
    pub(crate) bytes: Option<i64>,
    /// The length of a video or a GIF, when known.
    pub(crate) duration_ms: Option<i64>,
}

impl Quality {
    fn new(width: i64, height: i64, extension: &str, bytes: Option<i64>) -> Self {
        Self {
            width,
            height,
            format: Format::of(extension),
            bytes,
            duration_ms: None,
        }
    }

    fn lasting(self, duration_ms: Option<i64>) -> Self {
        Self {
            duration_ms: duration_ms.filter(|ms| *ms > 0),
            ..self
        }
    }
}

/// Whether two copies last as long as one clip does; a length nobody knows passes.
fn same_length(a: Quality, b: Quality) -> bool {
    match (a.duration_ms, b.duration_ms) {
        (Some(a), Some(b)) => duplicates::close_durations(a, b),
        _ => true,
    }
}

/// Why `candidate` cannot replace `current`, from what is known of both, or `None` when it may:
/// another format, another length, or no better.
fn refusal(candidate: Quality, current: Quality) -> Option<Outcome> {
    if !candidate.format.replaces(current.format) {
        Some(Outcome::OtherFormat)
    } else if !same_length(candidate, current) {
        Some(Outcome::OtherLength)
    } else if !better(candidate, current) {
        Some(Outcome::NotBetter)
    } else {
        None
    }
}

/// Whether `candidate` is better than `current`: a video or a GIF only in its own format; more
/// pixels; with as many pixels, a lossless file over a lossy one; in the same format, a larger
/// file, which is less compressed. A size nobody knows never wins, and as many pixels in as many
/// bytes is the same file.
pub(crate) fn better(candidate: Quality, current: Quality) -> bool {
    if !candidate.format.replaces(current.format) {
        return false;
    }
    let (a, b) = (
        candidate.width * candidate.height,
        current.width * current.height,
    );
    if a != b {
        return a > b;
    }
    // As many pixels in as many bytes is the same file: a file known only from sync has no
    // extension, so its format is unknown.
    if candidate.bytes.is_some() && candidate.bytes == current.bytes {
        return false;
    }
    let lossless = |q: Quality| q.format == Format::Lossless;
    if lossless(candidate) != lossless(current) {
        return lossless(candidate);
    }
    matches!((candidate.bytes, current.bytes), (Some(a), Some(b)) if a > b)
}

/// Moves what the person added to the file `old` to every copy of the file `new`: tags and the
/// tags they removed, stars, read and opened marks, found sources, relations, favorites, the
/// WD14 result and the Library place. Rows already on `new` stay; of two stars or two marks, the
/// later one stays. Returns whether `old` still had anything to move.
pub(crate) fn move_file_data(c: &Connection, old: &str, new: &str) -> Result<bool> {
    let new_exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1)",
        [new],
        |r| r.get(0),
    )?;
    if old == new || !new_exists {
        return Ok(false);
    }
    // `?1` is the old hash, `?2` the new one; `n` is every copy of the new file.
    const OLD_IDS: &str = "(SELECT id FROM files WHERE sha256 = ?1)";
    let statements = [
        "INSERT OR IGNORE INTO file_tags (file_id, tag, canonical_tag, category, source, score, source_url, created_at, updated_at)
         SELECT n.id, t.tag, t.canonical_tag, t.category, t.source, t.score, t.source_url, t.created_at, t.updated_at
         FROM file_tags t JOIN files o ON o.id = t.file_id AND o.sha256 = ?1 JOIN files n ON n.sha256 = ?2".to_owned(),
        "INSERT OR IGNORE INTO file_tag_suppressions (file_id, tag, created_at)
         SELECT n.id, s.tag, s.created_at
         FROM file_tag_suppressions s JOIN files o ON o.id = s.file_id AND o.sha256 = ?1 JOIN files n ON n.sha256 = ?2".to_owned(),
        "INSERT OR IGNORE INTO file_post_relations (file_id, source, remote_id, parent_id, has_children, pool_ids, updated_at)
         SELECT n.id, r.source, r.remote_id, r.parent_id, r.has_children, r.pool_ids, r.updated_at
         FROM file_post_relations r JOIN files o ON o.id = r.file_id AND o.sha256 = ?1 JOIN files n ON n.sha256 = ?2".to_owned(),
        "INSERT INTO file_votes (file_id, score, last_vote_at)
         SELECT n.id, v.score, v.last_vote_at FROM files n,
           (SELECT score, last_vote_at FROM file_votes WHERE file_id IN (SELECT id FROM files WHERE sha256 = ?1)
            ORDER BY last_vote_at DESC LIMIT 1) v
         WHERE n.sha256 = ?2
         ON CONFLICT(file_id) DO UPDATE SET score = excluded.score, last_vote_at = excluded.last_vote_at
         WHERE excluded.last_vote_at > file_votes.last_vote_at".to_owned(),
        "INSERT INTO read_marks (scope, item_key, user_id, read_at)
         SELECT m.scope, n.id, m.user_id, max(m.read_at)
         FROM read_marks m JOIN files o ON o.id = m.item_key AND o.sha256 = ?1 JOIN files n ON n.sha256 = ?2
         WHERE m.scope IN ('file', 'opened') GROUP BY m.scope, n.id, m.user_id
         ON CONFLICT(scope, item_key, user_id) DO UPDATE SET read_at = max(read_at, excluded.read_at)".to_owned(),
        // One run per provider is what a file shows, so they go to one copy.
        format!("UPDATE provider_runs SET file_id = (SELECT id FROM files WHERE sha256 = ?2 ORDER BY created_at, id LIMIT 1)
         WHERE file_id IN {OLD_IDS}"),
        "INSERT OR IGNORE INTO wd14_results (sha256, model, results, updated_at)
         SELECT ?2, model, results, updated_at FROM wd14_results WHERE sha256 = ?1".to_owned(),
        "INSERT OR IGNORE INTO kept_files (sha256, downloaded) SELECT ?2, downloaded FROM kept_files WHERE sha256 = ?1".to_owned(),
        format!("UPDATE favorite_items SET file_path = (SELECT path FROM files WHERE sha256 = ?2 ORDER BY created_at, id LIMIT 1),
           updated_at = {NOW}
         WHERE file_path IN (SELECT path FROM files WHERE sha256 = ?1)"),
        "UPDATE files SET gallery_at = (SELECT min(gallery_at) FROM files WHERE sha256 IN (?1, ?2))
         WHERE sha256 = ?2 AND gallery_at > (SELECT min(gallery_at) FROM files WHERE sha256 IN (?1, ?2))".to_owned(),
        "UPDATE files SET raised_at = (SELECT max(raised_at) FROM files WHERE sha256 = ?1)
         WHERE sha256 = ?2 AND (SELECT max(raised_at) FROM files WHERE sha256 = ?1) > coalesce(raised_at, '')".to_owned(),
    ];
    let mut moved = 0;
    for sql in &statements {
        moved += c.execute(sql, params![old, new])?;
    }
    for table in [
        "file_tags",
        "file_tag_suppressions",
        "file_post_relations",
        "file_votes",
    ] {
        moved += c.execute(
            &format!("DELETE FROM {table} WHERE file_id IN {OLD_IDS}"),
            [old],
        )?;
    }
    moved += c.execute(
        &format!(
            "DELETE FROM read_marks WHERE scope IN ('file', 'opened') AND item_key IN {OLD_IDS}"
        ),
        [old],
    )?;
    Ok(moved > 0)
}

/// Records that `old` was replaced by `new`, so every device moves what still reaches `old`.
pub(crate) fn record(c: &Connection, old: &str, new: &str) -> Result<()> {
    c.execute(
        &format!(
            "INSERT INTO file_replacements (old_sha256, new_sha256, replaced_at) VALUES (?1, ?2, {NOW})
             ON CONFLICT(old_sha256) DO UPDATE SET new_sha256 = excluded.new_sha256, replaced_at = excluded.replaced_at"
        ),
        params![old, new],
    )?;
    Ok(())
}

/// Moves to the new file what reached a replaced file late: a tag, a star or a mark another
/// device gave the old file before it heard of the replacement. A replaced file restored from
/// the trash keeps what it has. Returns how many files had something moved.
pub(crate) fn realign(c: &mut Connection) -> Result<usize> {
    let pairs: Vec<(String, String)> = {
        let mut s = c.prepare(
            "SELECT r.old_sha256, r.new_sha256 FROM file_replacements r
             WHERE r.old_sha256 IN (SELECT sha256 FROM trash)
               AND EXISTS (SELECT 1 FROM files WHERE sha256 = r.old_sha256)
               AND EXISTS (SELECT 1 FROM files WHERE sha256 = r.new_sha256)",
        )?;
        let rows = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    let tx = c.transaction()?;
    let mut moved = 0;
    for (old, new) in pairs {
        if move_file_data(&tx, &old, &new)? {
            moved += 1;
        }
    }
    tx.commit()?;
    Ok(moved)
}

/// A library file that could be replaced.
#[derive(Clone, Debug)]
struct Local {
    id: String,
    sha: String,
    path: String,
    folder: String,
    quality: Quality,
}

/// A post that may show the file's picture: one of its favorites, or a post it has tags from.
#[derive(Clone, Debug)]
struct Candidate {
    provider: String,
    remote_id: String,
    favorite: bool,
}

/// The outcome of comparing one post with a file, kept in `quality_checks`.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Replaced,
    NotBetter,
    OtherPicture,
    Unavailable,
    /// The comparison failed for this post; it is tried again after [`RETRY_FAILED`].
    Failed,
    /// The post says its file is better; the worker downloads it.
    Queued,
    /// The post gives no size, so nothing can be compared; it is not asked again.
    NoSize,
    /// A video or a GIF in another format, which never replaces one.
    OtherFormat,
    /// A video or a GIF of another length: another cut of the clip.
    OtherLength,
    /// A video with other sound, or with none where the library file has some.
    OtherSound,
}

impl Outcome {
    fn text(&self) -> &'static str {
        match self {
            Self::Replaced => "replaced",
            Self::NotBetter => "not-better",
            Self::OtherPicture => "other-picture",
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
            Self::Queued => "queued",
            Self::NoSize => "no-size",
            Self::OtherFormat => "other-format",
            Self::OtherLength => "other-length",
            Self::OtherSound => "other-sound",
        }
    }
}

fn enabled(c: &Connection) -> Result<bool> {
    Ok(read_setting(c, SETTING_KEY, &json!(false))?.as_bool() == Some(true))
}

/// The files this device can replace: pictures, videos and GIFs it holds and can read, not in the
/// trash or replaced, that have a favorite (`?1` is its owner) or, when `?2` (see
/// [`found_posts`]), tags found on a site.
fn eligible() -> String {
    // The iPhone cannot read a frame of a WebM, so it leaves those to a desktop.
    let unreadable: String = media::unreadable_extensions()
        .iter()
        .map(|extension| format!(" AND lower(f.path) NOT LIKE '%.{extension}'"))
        .collect();
    format!(
        "FROM files f JOIN library_folders lf ON lf.id = f.folder_id
    WHERE lf.type = 'LOCAL' AND f.location_type = 'LOCAL' AND f.media_type IN ('IMAGE', 'VIDEO')
      AND f.width > 0 AND f.height > 0{unreadable}
      AND f.sha256 NOT IN (SELECT sha256 FROM trash)
      AND f.sha256 NOT IN (SELECT old_sha256 FROM file_replacements)
      AND (EXISTS (SELECT 1 FROM favorite_items fi WHERE fi.user_id = ?1 AND fi.file_path = f.path)
        OR (?2 AND EXISTS (SELECT 1 FROM file_tags t WHERE t.file_id = f.id AND t.source_url IS NOT NULL
                     AND t.source NOT IN ('MANUAL', 'WD14'))))"
    )
}

/// Whether posts found by tagging may replace a file. Such a post is not a favorite, so it
/// brings a file no other device can get unless its original goes to the sync folder.
fn found_posts(c: &Connection) -> Result<bool> {
    Ok(crate::originals::uploads(c)? || !crate::sync::connected(c)?)
}

/// Whether a post is due for a comparison with a file: `?1` the file's hash, `?2` and `?3` the
/// post, `?4` whether the post is a favorite whose sync decides (see [`assess`]), `?5` whether it
/// is a favorite, `?6` [`RETRY_FAILED`] and `?7` [`RECHECK_FOUND`].
const DUE: &str = "SELECT CASE
      WHEN q.outcome IS NULL THEN NOT ?4
      WHEN q.outcome = 'queued' THEN 1
      WHEN q.outcome = 'failed' THEN q.checked_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?6)
      WHEN ?5 OR q.outcome = 'no-size' THEN 0
      ELSE q.checked_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?7)
    END
    FROM (SELECT 1) LEFT JOIN quality_checks q ON q.sha256 = ?1 AND q.provider = ?2 AND q.remote_id = ?3";

/// Files this device holds that have a post not compared yet, at most [`BATCH`], leaving out
/// the hashes in `skipped`.
fn waiting(
    c: &Connection,
    sites: &[Site],
    skipped: &std::collections::HashSet<String>,
) -> Result<Vec<(Local, Vec<Candidate>)>> {
    let others = found_posts(c)?;
    let mut s = c.prepare(&format!(
        "SELECT f.id, f.sha256, f.path, lf.path, f.width, f.height, f.size_bytes, f.duration_ms {}
             ORDER BY f.created_at DESC, f.id LIMIT ?3 OFFSET ?4",
        eligible()
    ))?;
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut offset = 0;
    while found.len() < BATCH {
        let page: Vec<Local> = s
            .query_map(params![OWNER_ID, others, PAGE, offset], |r| {
                let path: String = r.get(2)?;
                Ok(Local {
                    id: r.get(0)?,
                    sha: r.get(1)?,
                    quality: Quality::new(r.get(4)?, r.get(5)?, &extension(&path), Some(r.get(6)?))
                        .lasting(r.get(7)?),
                    path,
                    folder: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if page.is_empty() {
            break;
        }
        offset += PAGE;
        for local in page {
            if found.len() >= BATCH {
                break;
            }
            if skipped.contains(&local.sha) || !seen.insert(local.sha.clone()) {
                continue;
            }
            let unchecked = unchecked(c, sites, &local, others)?;
            if !unchecked.is_empty() {
                found.push((local, unchecked));
            }
        }
    }
    Ok(found)
}

/// The posts of `local` due for a comparison, on sites that are on.
fn unchecked(
    c: &Connection,
    sites: &[Site],
    local: &Local,
    others: bool,
) -> Result<Vec<Candidate>> {
    let mut candidates = favorites(c, &local.path)?;
    if others {
        for (source, url) in source_store::known_sources(c, &local.id)? {
            let Some(site) = sites
                .iter()
                .find(|s| provider(s) == source || s.id == source)
            else {
                continue;
            };
            if let Some(remote_id) = source_store::candidate(site, &url) {
                candidates.push(Candidate {
                    provider: provider(site),
                    remote_id,
                    favorite: false,
                });
            }
        }
    }
    let mut unchecked = Vec::new();
    for candidate in candidates {
        // A post on a site turned off waits until it is on again.
        let Some(site) = sites
            .iter()
            .find(|s| s.enabled && provider(s) == candidate.provider)
        else {
            continue;
        };
        let decided_by_sync = candidate.favorite && crate::favorites::synced_daily(site);
        let due: bool = c.query_row(
            DUE,
            params![
                local.sha,
                candidate.provider,
                candidate.remote_id,
                decided_by_sync,
                candidate.favorite,
                RETRY_FAILED,
                RECHECK_FOUND
            ],
            |r| r.get(0),
        )?;
        // A favorite and a found post may be the same post; the favorite comes first.
        if due
            && !unchecked.iter().any(|u: &Candidate| {
                u.provider == candidate.provider && u.remote_id == candidate.remote_id
            })
        {
            unchecked.push(candidate);
        }
    }
    Ok(unchecked)
}

/// The favorites saved as the file at `?2`. Without the index hint SQLite sorts through the
/// owner's whole favorites index to skip the `ORDER BY`, once per Library file in [`waiting`].
const FAVORITES: &str =
    "SELECT provider, remote_id FROM favorite_items INDEXED BY idx_favorite_items_file_path
    WHERE user_id = ?1 AND file_path = ?2 ORDER BY provider, remote_id";

fn favorites(c: &Connection, path: &str) -> Result<Vec<Candidate>> {
    let mut s = c.prepare(FAVORITES)?;
    let rows = s
        .query_map(params![OWNER_ID, path], |r| {
            Ok(Candidate {
                provider: r.get(0)?,
                remote_id: r.get(1)?,
                favorite: true,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// What a site says about its post, before anything is downloaded.
fn announced(post: &Value) -> Option<Quality> {
    // Posts carry their numbers as floats.
    let number = |field: &str| post[field].as_f64().filter(|n| *n >= 1.0).map(|n| n as i64);
    let width = number("width")?;
    let height = number("height")?;
    let extension = post["fileExt"].as_str()?.to_ascii_lowercase();
    // Sites give the length of a video in seconds.
    let duration = post["duration"]
        .as_f64()
        .map(|seconds| (seconds * 1000.0).round() as i64);
    Some(Quality::new(width, height, &extension, number("fileSize")).lasting(duration))
}

/// How a post's announced quality is stored, to notice when the site changes its file.
fn stamp(quality: Quality) -> String {
    format!(
        "{}x{} {} {}",
        quality.width,
        quality.height,
        quality.format.word(),
        quality.bytes.map_or("?".to_owned(), |b| b.to_string())
    )
}

/// Reads back what [`stamp`] stored.
fn stamped(text: &str) -> Option<Quality> {
    let mut parts = text.split(' ');
    let (width, height) = parts.next()?.split_once('x')?;
    Some(Quality {
        width: width.parse().ok()?,
        height: height.parse().ok()?,
        format: match parts.next()? {
            "lossless" => Format::Lossless,
            "lossy" => Format::Lossy,
            "clip" => Format::OtherClip,
            "other" => Format::Unsupported,
            word => Format::of(word),
        },
        bytes: parts.next()?.parse().ok(),
        duration_ms: None,
    })
}

/// Orders the favorites of the file `sha`, given as `(provider, remote_id)` by `post`, so those
/// whose site last said its file is this very file come first (see [`assess`]); the others keep
/// their order. A file downloaded from another post is a different file, so opening it from
/// that post would download again.
pub(crate) fn own_copy_first<T>(
    c: &Connection,
    sha: &str,
    posts: Vec<T>,
    post: impl Fn(&T) -> (String, String),
) -> Result<Vec<T>> {
    // A file only on another device has no extension in its path, so the format is left out.
    // One whose size was never read matches no post.
    let own: Option<(i64, i64, i64)> = c
        .query_row(
            "SELECT width, height, size_bytes FROM files
             WHERE sha256 = ?1 AND width > 0 AND height > 0 LIMIT 1",
            [sha],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let mut s = c.prepare(
        "SELECT announced FROM quality_checks WHERE sha256 = ?1 AND provider = ?2 AND remote_id = ?3",
    )?;
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for item in posts {
        let (provider, remote_id) = post(&item);
        let said: Option<String> = s
            .query_row(params![sha, provider, remote_id], |r| r.get(0))
            .optional()?
            .flatten();
        let same = said
            .as_deref()
            .and_then(stamped)
            .is_some_and(|q| own == Some((q.width, q.height, q.bytes.unwrap_or(-1))));
        if same {
            first.push(item);
        } else {
            rest.push(item);
        }
    }
    first.extend(rest);
    Ok(first)
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Compares what a favorite's post says about its file with the library file `file_id`, as the
/// favorites sync reads the post anyway. A post said to be better is queued for the worker to
/// download; one that is not, or that is a video or a GIF of another format or length, is
/// recorded so, with no request. A post whose file the site changed since it was last looked at
/// is looked at again. A post that does not say what its file is gets recorded as giving no size,
/// so the worker does not ask for it.
pub(crate) fn assess(
    c: &Connection,
    file_id: &str,
    provider: &str,
    remote_id: &str,
    post: &Value,
) -> Result<()> {
    let local = c
        .query_row(
            "SELECT sha256, path, width, height, size_bytes, duration_ms FROM files
             WHERE id = ?1 AND media_type IN ('IMAGE', 'VIDEO') AND width > 0 AND height > 0",
            [file_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Quality::new(
                        r.get(2)?,
                        r.get(3)?,
                        &extension(&r.get::<_, String>(1)?),
                        r.get(4)?,
                    )
                    .lasting(r.get(5)?),
                ))
            },
        )
        .optional()?;
    let Some((sha, quality)) = local else {
        return Ok(());
    };
    let outcome = match announced(post) {
        Some(remote) => refusal(remote, quality).unwrap_or(Outcome::Queued),
        None => Outcome::NoSize,
    };
    remember(c, &sha, provider, remote_id, outcome, announced(post))
}

/// Records that the file `sha` was saved from `post`: comparing the two would cost a request
/// for nothing.
pub(crate) fn saved_from(
    c: &Connection,
    sha: &str,
    provider: &str,
    remote_id: &str,
    post: &Value,
) -> Result<()> {
    let remote = announced(post);
    let outcome = match remote {
        Some(_) => Outcome::NotBetter,
        None => Outcome::NoSize,
    };
    remember(c, sha, provider, remote_id, outcome, remote)
}

/// Writes what a post said about its file, unless the post says what was already recorded.
fn remember(
    c: &Connection,
    sha: &str,
    provider: &str,
    remote_id: &str,
    outcome: Outcome,
    remote: Option<Quality>,
) -> Result<()> {
    c.execute(
        &format!("INSERT INTO quality_checks (sha256, provider, remote_id, checked_at, outcome, announced)
         VALUES (?1, ?2, ?3, {NOW}, ?4, ?5)
         ON CONFLICT(sha256, provider, remote_id) DO UPDATE SET
           checked_at = excluded.checked_at, outcome = excluded.outcome, announced = excluded.announced
         WHERE quality_checks.announced IS NOT excluded.announced"),
        params![sha, provider, remote_id, outcome.text(), remote.map(stamp)],
    )?;
    Ok(())
}

/// The quality of a file and whether it has sound, read from the file itself as the library
/// reads it, so a picture turned by EXIF has the size the library gives it.
async fn measured(path: &Path, extension: &str) -> Option<(Quality, bool)> {
    let format = Format::of(extension);
    let probe = media::probe(path, format.kind())
        .await
        .map_err(|error| eprintln!("[developer] Cannot measure a copy from a site: {error}"))
        .ok()?;
    let bytes = tokio::fs::metadata(path).await.ok()?.len() as i64;
    let quality = Quality::new(probe.width?, probe.height?, extension, Some(bytes))
        .lasting(probe.duration_ms);
    Some((quality, probe.audio))
}

/// Compares `candidate`'s post with `local` and, when it shows the same file better, puts it in
/// the library in place of `local`. Nothing is downloaded unless the site says its file is
/// better. Also returns what the post says about its file. `None` when the post must wait for a
/// later round with nothing recorded: a video or a GIF off Wi-Fi on an iPhone, or a copy the disk
/// has no room for.
async fn compare(
    db: &Database,
    t: &Transport,
    site: &Site,
    local: &Local,
    candidate: &Candidate,
) -> Result<Option<(Outcome, Option<Quality>)>> {
    if local.quality.format.clip() && !on_unmetered() {
        return Ok(None);
    }
    let Some(post) = engines::single(t, site, &candidate.remote_id).await? else {
        return Ok(Some((Outcome::Unavailable, None)));
    };
    let Some(remote) = announced(&post) else {
        return Ok(Some((Outcome::NoSize, None)));
    };
    if let Some(outcome) = refusal(remote, local.quality) {
        return Ok(Some((outcome, Some(remote))));
    }
    if !room_for(db, remote, &site.id) {
        return Ok(None);
    }
    Ok(Some((
        upgrade(db, t, site, local, candidate, post).await?,
        Some(remote),
    )))
}

/// Whether the library disk holds a copy of `remote`'s size and still keeps
/// [`favorite_library::FREE_SPACE_MARGIN`] free. A disk whose free space cannot be read passes.
fn room_for(db: &Database, remote: Quality, site: &str) -> bool {
    let needed = remote.bytes.unwrap_or(0).max(0) as u64 + favorite_library::FREE_SPACE_MARGIN;
    match favorite_library::free_space(&db.library().root) {
        Some(free) if free < needed => {
            eprintln!(
                "[developer] A better copy from {site} waits for room on the disk: {} MiB free, {} MiB needed",
                free >> 20,
                needed >> 20
            );
            false
        }
        _ => true,
    }
}

/// Downloads `post`, said to be better than `local`, and replaces `local` when it is.
async fn upgrade(
    db: &Database,
    t: &Transport,
    site: &Site,
    local: &Local,
    candidate: &Candidate,
    post: Value,
) -> Result<Outcome> {
    let download =
        favorite_library::fetch_replacement(db, t, site, &candidate.remote_id, post).await?;
    let Some((remote, sound)) = measured(download.file(), download.extension()).await else {
        return Ok(Outcome::NotBetter);
    };
    if let Some(outcome) = refusal(remote, local.quality) {
        return Ok(outcome);
    }
    let original = db
        .library()
        .resolve_file(Path::new(&local.folder), Path::new(&local.path))?;
    let mismatch = if local.quality.format.clip() {
        clip_mismatch(
            &original,
            local.quality.format,
            download.file(),
            remote,
            sound,
        )
        .await?
    } else {
        picture_mismatch(&original, download.file()).await
    };
    match mismatch {
        Some(outcome) => Ok(outcome),
        None => replace(db, site, local, candidate, download).await,
    }
}

/// Why the downloaded picture `copy` is not the library picture `original`, or `None` when it is.
async fn picture_mismatch(original: &Path, copy: &Path) -> Option<Outcome> {
    let (Some(remote), Some(local)) = (
        gallery_matches::signature(copy).await,
        gallery_matches::signature(original).await,
    ) else {
        return Some(Outcome::OtherPicture);
    };
    (!gallery_matches::same_picture(&remote, &local)).then_some(Outcome::OtherPicture)
}

/// Why the downloaded clip `copy`, measured as `remote` with or without `sound`, is not the
/// library clip `original`, or `None` when it is: the same length, the same frames at the same
/// moments, and the same sound, or sound where `original` has none.
async fn clip_mismatch(
    original: &Path,
    format: Format,
    copy: &Path,
    remote: Quality,
    sound: bool,
) -> Result<Option<Outcome>> {
    let kind = format.kind();
    let own = media::probe(original, kind).await?;
    let local = Quality {
        duration_ms: own.duration_ms,
        ..remote
    };
    if !same_length(remote, local) {
        return Ok(Some(Outcome::OtherLength));
    }
    // The same moments in both: within the 2% the lengths may differ, a quarter of each could be
    // most of a second apart.
    let seconds = remote
        .duration_ms
        .into_iter()
        .chain(own.duration_ms)
        .min()
        .unwrap_or(0) as f64
        / 1000.0;
    let options = duplicates::Options::default();
    let moments = duplicates::clip_moments(seconds, options.video_frames);
    let size = options.sample_size;
    let (a, b) = (
        duplicates::clip_frames(original, kind, &moments, size).await,
        duplicates::clip_frames(copy, kind, &moments, size).await,
    );
    // A frame either file did not give would leave fewer moments to tell two clips apart.
    if a.len() != moments.len() || !duplicates::same_clip(&a, &b) {
        return Ok(Some(Outcome::OtherPicture));
    }
    // With no length, no window of sound can be placed in both.
    if own.audio && (!sound || seconds <= 0.0) {
        return Ok(Some(Outcome::OtherSound));
    }
    if own.audio {
        for moment in &moments {
            let (start, length) = media::sound_window(*moment, seconds);
            // A sound this device cannot read would fail the same way after every download, so
            // the file is kept rather than the copy downloaded again each day.
            let (a, b) = match (
                media::sound(original, start, length).await,
                media::sound(copy, start, length).await,
            ) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(error), _) | (_, Err(error)) => {
                    eprintln!("[developer] Cannot read the sound of a clip to compare: {error}");
                    return Ok(Some(Outcome::OtherSound));
                }
            };
            if !media::same_sound(&media::loudness(&a), &media::loudness(&b)) {
                return Ok(Some(Outcome::OtherSound));
            }
        }
    }
    Ok(None)
}

/// Saves the better copy, moves `local`'s data to it and moves `local` to the trash.
async fn replace(
    db: &Database,
    site: &Site,
    local: &Local,
    candidate: &Candidate,
    download: favorite_library::Download,
) -> Result<Outcome> {
    // A task of its own finishes when the round is dropped, as when iOS ends the background
    // window: stopping between the save and the move would split the picture's data in two.
    let (db, site, local, candidate) = (db.clone(), site.clone(), local.clone(), candidate.clone());
    tokio::spawn(async move { swap(&db, &site, &local, &candidate, download).await })
        .await
        .map_err(|_| crate::Error::Storage("Replacing a library file was interrupted.".into()))?
}

async fn swap(
    db: &Database,
    site: &Site,
    local: &Local,
    candidate: &Candidate,
    download: favorite_library::Download,
) -> Result<Outcome> {
    {
        let _writes = db.favorites.writes.lock().await;
        let (sha, path, provider, remote_id) = (
            local.sha.clone(),
            local.path.clone(),
            candidate.provider.clone(),
            candidate.remote_id.clone(),
        );
        let favorite = candidate.favorite;
        // The person may have removed the favorite or deleted the file during the download.
        let current: bool = db
            .call(move |c| {
                let trashed: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM trash WHERE sha256 = ?1)",
                    [&sha],
                    |r| r.get(0),
                )?;
                let linked = !favorite
                    || c.query_row(
                        "SELECT 1 FROM favorite_items WHERE user_id = ?1 AND provider = ?2 AND remote_id = ?3 AND file_path = ?4",
                        params![OWNER_ID, provider, remote_id, path],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                Ok(!trashed && linked)
            })
            .await?;
        if !current {
            return Ok(Outcome::NotBetter);
        }
        let new_id =
            favorite_library::save(db, site, &candidate.remote_id, download, favorite).await?;
        let old = local.sha.clone();
        db.call(move |c| {
            let tx = c.transaction()?;
            let new: String =
                tx.query_row("SELECT sha256 FROM files WHERE id = ?1", [&new_id], |r| {
                    r.get(0)
                })?;
            move_file_data(&tx, &old, &new)?;
            record(&tx, &old, &new)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    }
    // No favorite points at the old file any more, so the trash removes none from the sites.
    crate::originals::delete(db, &local.id).await?;
    Ok(Outcome::Replaced)
}

/// Rounds never overlap: the iPhone's background window and the app's worker may both start one,
/// and two rounds would download and compare the same posts.
static ROUND: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What one round did.
struct Round {
    /// Comparisons that reached an outcome; a failed one is tried again in a later round.
    compared: usize,
    replaced: usize,
}

/// Compares the posts due in one round. Returns how many files were replaced.
#[cfg(test)]
pub(crate) async fn check(db: &Database, t: &Transport) -> Result<usize> {
    Ok(round(db, t, &mut std::collections::HashSet::new())
        .await?
        .replaced)
}

/// Runs rounds until no post is due, or only posts on sites that do not answer, or that wait for
/// Wi-Fi or disk space, are. Returns how many files were replaced.
pub(crate) async fn catch_up(db: &Database, t: &Transport) -> Result<usize> {
    live(|l| l.waiting_wifi = false);
    // Files that wait are left out of the next rounds, or a full batch of them would hold back
    // every file behind it.
    let mut waiting_files = std::collections::HashSet::new();
    let mut replaced = 0;
    loop {
        let left_before = waiting_files.len();
        let round = round(db, t, &mut waiting_files).await?;
        replaced += round.replaced;
        if round.compared == 0 && waiting_files.len() == left_before {
            return Ok(replaced);
        }
    }
}

/// One round; `waiting_files` are the hashes of files left for later, which it skips and adds to.
async fn round(
    db: &Database,
    t: &Transport,
    waiting_files: &mut std::collections::HashSet<String>,
) -> Result<Round> {
    let _round = ROUND.lock().await;
    let sites = boorus::sites(db).await?;
    let lookup = sites.clone();
    let skipped = waiting_files.clone();
    let waiting = db
        .background_read(move |c| {
            if !enabled(c)? {
                return Ok(Vec::new());
            }
            waiting(c, &lookup, &skipped)
        })
        .await?;
    let (mut compared, mut replaced) = (0, 0);
    // Sites that did not answer or asked for a pause; their posts wait for a later round.
    let mut resting = std::collections::HashSet::new();
    for (local, candidates) in waiting {
        for candidate in candidates {
            let Some(site) = sites
                .iter()
                .find(|s| s.enabled && provider(s) == candidate.provider)
                .filter(|s| !resting.contains(&s.id))
            else {
                continue;
            };
            live(|l| l.state = "waiting");
            tokio::time::sleep(GAP).await;
            crate::favorite_links::wait_for_quiet().await;
            // The person may turn it off during the round.
            if !db.call(|c| enabled(c)).await? {
                live(|l| l.state = "idle");
                return Ok(Round { compared, replaced });
            }
            live(|l| l.state = "checking");
            let (outcome, remote) = match compare(db, t, site, &local, &candidate).await {
                Ok(Some(result)) => result,
                Ok(None) => {
                    if !on_unmetered() {
                        live(|l| l.waiting_wifi = true);
                    }
                    waiting_files.insert(local.sha.clone());
                    continue;
                }
                Err(error) => {
                    eprintln!(
                        "[developer] Cannot compare a post of {} with a library file: {error}",
                        site.id
                    );
                    if crate::booru_http::site_unavailable(&error) {
                        resting.insert(site.id.clone());
                        continue;
                    }
                    (Outcome::Failed, None)
                }
            };
            let (sha, provider, remote_id, text, stamp) = (
                local.sha.clone(),
                candidate.provider.clone(),
                candidate.remote_id.clone(),
                outcome.text(),
                remote.map(stamp),
            );
            db.call(move |c| {
                c.execute(
                    &format!("INSERT INTO quality_checks (sha256, provider, remote_id, checked_at, outcome, announced)
                     VALUES (?1, ?2, ?3, {NOW}, ?4, ?5)
                     ON CONFLICT(sha256, provider, remote_id) DO UPDATE SET checked_at = excluded.checked_at,
                       outcome = excluded.outcome, announced = coalesce(excluded.announced, quality_checks.announced)"),
                    params![sha, provider, remote_id, text, stamp],
                )?;
                Ok(())
            })
            .await?;
            compared += 1;
            if outcome == Outcome::Replaced {
                eprintln!(
                    "[developer] A library file was replaced by a better copy from {}",
                    site.id
                );
                replaced += 1;
                break;
            }
        }
    }
    live(|l| l.state = "idle");
    Ok(Round { compared, replaced })
}

/// Checks the library in the background: rounds one after another while posts are due, then a
/// rest of [`PERIOD`].
pub(crate) async fn watch(db: Database) {
    let t = Transport::default();
    loop {
        live(|l| {
            l.state = "waiting";
            l.next_round_at = None;
        });
        crate::favorite_links::wait_for_quiet().await;
        if let Err(error) = catch_up(&db, &t).await {
            eprintln!("[developer] Cannot look for better copies of library files: {error}");
        }
        let next = SystemTime::now() + PERIOD;
        live(|l| {
            l.state = "idle";
            l.next_round_at = next
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as u64);
        });
        tokio::select! {
            () = tokio::time::sleep(PERIOD) => {}
            () = WAKE.notified() => {}
        }
    }
}

pub(crate) fn routes() -> Router<Database> {
    Router::new().route("/best-quality/status", get(status))
}

async fn status(State(db): State<Database>) -> Result<Json<Value>> {
    let mut summary = db.call(summary).await?;
    let l = live_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    summary["state"] = json!(l.state);
    summary["nextRoundAt"] = json!(l.next_round_at);
    summary["waitingForWifi"] = json!(l.waiting_wifi);
    Ok(Json(summary))
}

/// What the library holds for the progress panel: pictures with a post to compare, those
/// compared at least once, the outcome of every comparison and the latest replacements.
fn summary(c: &mut Connection) -> Result<Value> {
    let others = found_posts(c)?;
    let eligible = eligible();
    let pictures: i64 = c.query_row(
        &format!("SELECT count(DISTINCT f.sha256) {eligible}"),
        params![OWNER_ID, others],
        |r| r.get(0),
    )?;
    let replaced: i64 = c.query_row("SELECT count(*) FROM file_replacements", [], |r| r.get(0))?;
    // Replacements of pictures whose new file this device holds; the others were another
    // device's pictures.
    let replaced_here: i64 = c.query_row(
        &format!("SELECT count(*) FROM file_replacements WHERE new_sha256 IN (SELECT f.sha256 {eligible})"),
        params![OWNER_ID, others],
        |r| r.get(0),
    )?;
    // A queued or failed post has not been compared yet.
    let compared: i64 = c.query_row(
        &format!(
            "SELECT count(DISTINCT f.sha256) {eligible} AND EXISTS (SELECT 1 FROM quality_checks q
           WHERE q.sha256 = f.sha256 AND q.outcome NOT IN ('queued', 'failed'))"
        ),
        params![OWNER_ID, others],
        |r| r.get(0),
    )?;
    let mut outcomes = json!({"replaced": 0, "not-better": 0, "other-picture": 0, "unavailable": 0,
        "queued": 0, "failed": 0, "no-size": 0, "other-format": 0, "other-length": 0, "other-sound": 0});
    {
        // Only the pictures counted above: the favorites sync also records posts of pictures
        // whose original is on another device, which that device compares.
        let mut s = c.prepare(&format!(
            "SELECT outcome, count(*) FROM quality_checks
             WHERE outcome <> 'replaced' AND sha256 IN (SELECT f.sha256 {eligible})
             GROUP BY outcome"
        ))?;
        let rows = s.query_map(params![OWNER_ID, others], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (outcome, count) = row?;
            outcomes[outcome] = json!(count);
        }
    }
    // Replacements sync, so this counts those of every device, as the list below shows them.
    outcomes["replaced"] = json!(replaced);
    // A copy whose size was never read shows as unknown.
    let copy = |r: &rusqlite::Row, at: usize| -> rusqlite::Result<Value> {
        let size = (
            r.get::<_, Option<i64>>(at)?,
            r.get::<_, Option<i64>>(at + 1)?,
        );
        Ok(match (r.get::<_, Option<String>>(at + 3)?, size) {
            (Some(path), (Some(width), Some(height))) => json!({
                "width": width,
                "height": height,
                "bytes": r.get::<_, i64>(at + 2)?,
                "extension": extension(&path),
            }),
            _ => Value::Null,
        })
    };
    let recent: Vec<Value> = {
        let mut s = c.prepare(
            "SELECT r.replaced_at,
               (SELECT provider FROM quality_checks q WHERE q.sha256 = r.old_sha256 AND q.outcome = 'replaced'
                ORDER BY q.checked_at DESC LIMIT 1),
               (SELECT id FROM files WHERE sha256 = r.new_sha256 ORDER BY created_at, id LIMIT 1),
               o.width, o.height, o.size_bytes, o.path, n.width, n.height, n.size_bytes, n.path
             FROM file_replacements r
             LEFT JOIN files o ON o.id = (SELECT id FROM files WHERE sha256 = r.old_sha256 LIMIT 1)
             LEFT JOIN files n ON n.id = (SELECT id FROM files WHERE sha256 = r.new_sha256 LIMIT 1)
             ORDER BY r.replaced_at DESC LIMIT 10",
        )?;
        let rows = s
            .query_map([], |r| {
                Ok(json!({
                    "replacedAt": r.get::<_, String>(0)?,
                    "provider": r.get::<_, Option<String>>(1)?,
                    "fileId": r.get::<_, Option<String>>(2)?,
                    "before": copy(r, 3)?,
                    "after": copy(r, 7)?,
                }))
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    Ok(json!({
        "enabled": enabled(c)?,
        "pictures": pictures + replaced_here,
        "compared": compared + replaced_here,
        "outcomes": outcomes,
        "recent": recent,
    }))
}

#[cfg(test)]
mod tests;
