//! Keeping the best copy of each picture. A post that shows a library picture at a higher
//! resolution, or at the same resolution with less compression, replaces the library file in
//! place: its tags, stars, read marks, favorites and Library place move to the new file, and the
//! old file goes to the trash. See `adr/0008-best-quality-replacements.md`.

use crate::{
    booru_engines as engines,
    booru_favorites::provider,
    booru_http::Transport,
    boorus::{self, Site},
    db::{read_setting, Database, OWNER_ID},
    favorite_library, gallery_matches,
    library::NOW,
    source_store, Result,
};
use axum::{extract::State, routing::get, Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) const SETTING_KEY: &str = "extra.keepBestQuality";
/// How often the worker looks for files to check when nothing changed.
const PERIOD: Duration = Duration::from_secs(30 * 60);
/// Files checked per round, so a large library spreads its downloads over time.
const BATCH: usize = 50;
/// Files read at once while looking for a batch.
const PAGE: i64 = 500;

/// What the worker is doing, for the progress panel in Extra.
struct Live {
    /// `idle`, `waiting` for the app to be quiet, or `checking` a post.
    state: &'static str,
    /// Milliseconds since 1970 when the next round starts, while `idle` after a round.
    next_round_at: Option<u64>,
    /// Comparisons that failed since the app started; they are tried again later.
    errors: u64,
}

/// Starts a round at once, when the person turns the option on.
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub(crate) fn wake() {
    WAKE.notify_one();
}

static LIVE: Mutex<Live> = Mutex::new(Live {
    state: "idle",
    next_round_at: None,
    errors: 0,
});

fn live(change: impl FnOnce(&mut Live)) {
    change(&mut LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
}

/// What decides which of two copies of a picture is better.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quality {
    pub(crate) width: i64,
    pub(crate) height: i64,
    pub(crate) lossless: bool,
    /// `None` when a site does not say how large its file is.
    pub(crate) bytes: Option<i64>,
}

impl Quality {
    fn new(width: i64, height: i64, extension: &str, bytes: Option<i64>) -> Self {
        Self {
            width,
            height,
            lossless: extension.eq_ignore_ascii_case("png"),
            bytes,
        }
    }
}

/// Whether `candidate` is better than `current`: more pixels; with as many pixels, a lossless
/// file over a lossy one; in the same format, a larger file, which is less compressed. A size
/// nobody knows never wins.
pub(crate) fn better(candidate: Quality, current: Quality) -> bool {
    let (a, b) = (
        candidate.width * candidate.height,
        current.width * current.height,
    );
    if a != b {
        return a > b;
    }
    if candidate.lossless != current.lossless {
        return candidate.lossless;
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
        "INSERT OR IGNORE INTO file_tags (file_id, tag, category, source, score, source_url, created_at, updated_at)
         SELECT n.id, t.tag, t.category, t.source, t.score, t.source_url, t.created_at, t.updated_at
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
}

impl Outcome {
    fn text(&self) -> &'static str {
        match self {
            Self::Replaced => "replaced",
            Self::NotBetter => "not-better",
            Self::OtherPicture => "other-picture",
            Self::Unavailable => "unavailable",
        }
    }
}

fn enabled(c: &Connection) -> Result<bool> {
    Ok(read_setting(c, SETTING_KEY, &json!(false))?.as_bool() == Some(true))
}

/// The pictures this device can replace: images it holds, not in the trash or replaced, that
/// have a favorite (`?1` is its owner) or tags found on a site.
const ELIGIBLE: &str = "FROM files f JOIN library_folders lf ON lf.id = f.folder_id
    WHERE lf.type = 'LOCAL' AND f.location_type = 'LOCAL' AND f.media_type = 'IMAGE'
      AND f.width > 0 AND f.height > 0
      AND f.sha256 NOT IN (SELECT sha256 FROM trash)
      AND f.sha256 NOT IN (SELECT old_sha256 FROM file_replacements)
      AND (EXISTS (SELECT 1 FROM favorite_items fi WHERE fi.user_id = ?1 AND fi.file_path = f.path)
        OR EXISTS (SELECT 1 FROM file_tags t WHERE t.file_id = f.id AND t.source_url IS NOT NULL
                     AND t.source NOT IN ('MANUAL', 'WD14')))";

/// Pictures this device holds that have a post not compared yet, at most [`BATCH`].
fn waiting(c: &Connection, sites: &[Site]) -> Result<Vec<(Local, Vec<Candidate>)>> {
    // A post that is not a favorite brings a file no other device can get unless its original
    // goes to the sync folder.
    let others = crate::originals::uploads(c)? || !crate::sync::connected(c)?;
    let mut s = c.prepare(&format!(
        "SELECT f.id, f.sha256, f.path, lf.path, f.width, f.height, f.size_bytes {ELIGIBLE}
             ORDER BY f.created_at DESC, f.id LIMIT ?2 OFFSET ?3"
    ))?;
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut offset = 0;
    while found.len() < BATCH {
        let page: Vec<Local> = s
            .query_map(params![OWNER_ID, PAGE, offset], |r| {
                let path: String = r.get(2)?;
                let extension = Path::new(&path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                Ok(Local {
                    id: r.get(0)?,
                    sha: r.get(1)?,
                    quality: Quality::new(r.get(4)?, r.get(5)?, &extension, Some(r.get(6)?)),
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
            let skipped = Path::new(&local.path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    gallery_matches::SKIPPED_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())
                });
            if skipped || !seen.insert(local.sha.clone()) {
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

/// The posts of `local` not compared with it yet.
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
        let checked: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM quality_checks WHERE sha256 = ?1 AND provider = ?2 AND remote_id = ?3)",
            params![local.sha, candidate.provider, candidate.remote_id],
            |r| r.get(0),
        )?;
        // A favorite and a found post may be the same post; the favorite comes first.
        if !checked
            && !unchecked.iter().any(|u: &Candidate| {
                u.provider == candidate.provider && u.remote_id == candidate.remote_id
            })
        {
            unchecked.push(candidate);
        }
    }
    Ok(unchecked)
}

fn favorites(c: &Connection, path: &str) -> Result<Vec<Candidate>> {
    let mut s = c.prepare(
        "SELECT provider, remote_id FROM favorite_items WHERE user_id = ?1 AND file_path = ?2 ORDER BY provider, remote_id",
    )?;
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
    if gallery_matches::SKIPPED_EXTENSIONS.contains(&extension.as_str()) {
        return None;
    }
    Some(Quality::new(width, height, &extension, number("fileSize")))
}

/// The quality of a downloaded picture, read from the file itself.
async fn measured(path: &Path, extension: &str) -> Option<Quality> {
    let owned = path.to_owned();
    // The downloaded file has no extension yet, so the format comes from its content.
    let (width, height) = tokio::task::spawn_blocking(move || {
        image::ImageReader::open(owned)?
            .with_guessed_format()?
            .into_dimensions()
            .map_err(std::io::Error::other)
    })
    .await
    .ok()?
    .ok()?;
    let bytes = tokio::fs::metadata(path).await.ok()?.len() as i64;
    Some(Quality::new(
        width.into(),
        height.into(),
        extension,
        Some(bytes),
    ))
}

/// Compares `candidate`'s post with `local` and, when it shows the same picture better, puts it
/// in the library in place of `local`. Nothing is downloaded unless the site says its file is
/// better.
async fn compare(
    db: &Database,
    t: &Transport,
    site: &Site,
    local: &Local,
    candidate: &Candidate,
) -> Result<Outcome> {
    let Some(post) = engines::single(t, site, &candidate.remote_id).await? else {
        return Ok(Outcome::Unavailable);
    };
    if !announced(&post).is_some_and(|remote| better(remote, local.quality)) {
        return Ok(Outcome::NotBetter);
    }
    let download = favorite_library::fetch(db, t, site, &candidate.remote_id, Some(post)).await?;
    let Some(remote) = measured(download.file(), download.extension()).await else {
        return Ok(Outcome::NotBetter);
    };
    if !better(remote, local.quality) {
        return Ok(Outcome::NotBetter);
    }
    let original = db
        .library()
        .resolve_file(Path::new(&local.folder), Path::new(&local.path))?;
    let (Some(theirs), Some(ours)) = (
        gallery_matches::signature(download.file()).await,
        gallery_matches::signature(&original).await,
    ) else {
        return Ok(Outcome::OtherPicture);
    };
    if !gallery_matches::same_picture(&theirs, &ours) {
        return Ok(Outcome::OtherPicture);
    }
    replace(db, site, local, candidate, download).await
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
        .map_err(|_| crate::Error::Storage("Replacing a library picture was interrupted.".into()))?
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

/// Compares every waiting post with its file once. Returns how many files were replaced.
pub(crate) async fn check(db: &Database, t: &Transport) -> Result<usize> {
    Ok(round(db, t).await?.replaced)
}

/// Runs rounds until no post is left to compare, or only posts that fail are. For the iPhone's
/// background window, which ends when iOS takes the time back.
pub(crate) async fn catch_up(db: &Database, t: &Transport) -> Result<usize> {
    let mut replaced = 0;
    loop {
        let round = round(db, t).await?;
        replaced += round.replaced;
        if round.compared == 0 {
            return Ok(replaced);
        }
    }
}

async fn round(db: &Database, t: &Transport) -> Result<Round> {
    let _round = ROUND.lock().await;
    let sites = boorus::sites(db).await?;
    let lookup = sites.clone();
    let waiting = db
        .call(move |c| {
            if !enabled(c)? {
                return Ok(Vec::new());
            }
            waiting(c, &lookup)
        })
        .await?;
    let (mut compared, mut replaced) = (0, 0);
    for (local, candidates) in waiting {
        for candidate in candidates {
            let Some(site) = sites
                .iter()
                .find(|s| s.enabled && provider(s) == candidate.provider)
            else {
                continue;
            };
            live(|l| l.state = "waiting");
            crate::favorite_links::wait_for_quiet().await;
            // The person may turn it off during the round.
            if !db.call(|c| enabled(c)).await? {
                live(|l| l.state = "idle");
                return Ok(Round { compared, replaced });
            }
            live(|l| l.state = "checking");
            let outcome = match compare(db, t, site, &local, &candidate).await {
                Ok(outcome) => outcome,
                // Tried again on a later round.
                Err(error) => {
                    live(|l| l.errors += 1);
                    eprintln!(
                        "[developer] Cannot compare a post of {} with a library picture: {error}",
                        site.id
                    );
                    continue;
                }
            };
            let (sha, provider, remote_id, text) = (
                local.sha.clone(),
                candidate.provider.clone(),
                candidate.remote_id.clone(),
                outcome.text(),
            );
            db.call(move |c| {
                c.execute(
                    &format!("INSERT OR REPLACE INTO quality_checks (sha256, provider, remote_id, checked_at, outcome)
                     VALUES (?1, ?2, ?3, {NOW}, ?4)"),
                    params![sha, provider, remote_id, text],
                )?;
                Ok(())
            })
            .await?;
            compared += 1;
            if outcome == Outcome::Replaced {
                eprintln!(
                    "[developer] A library picture was replaced by a better copy from {}",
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

/// Checks the library in the background, a batch every [`PERIOD`].
pub(crate) async fn watch(db: Database) {
    let t = Transport::default();
    loop {
        live(|l| {
            l.state = "waiting";
            l.next_round_at = None;
        });
        crate::favorite_links::wait_for_quiet().await;
        if let Err(error) = check(&db, &t).await {
            eprintln!("[developer] Cannot look for better copies of library pictures: {error}");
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
    let l = LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    summary["state"] = json!(l.state);
    summary["nextRoundAt"] = json!(l.next_round_at);
    summary["errors"] = json!(l.errors);
    Ok(Json(summary))
}

/// What the library holds for the progress panel: pictures with a post to compare, those
/// compared at least once, the outcome of every comparison and the latest replacements.
fn summary(c: &mut Connection) -> Result<Value> {
    let pictures: i64 = c.query_row(
        &format!("SELECT count(DISTINCT f.sha256) {ELIGIBLE}"),
        [OWNER_ID],
        |r| r.get(0),
    )?;
    let replaced: i64 = c.query_row("SELECT count(*) FROM file_replacements", [], |r| r.get(0))?;
    let compared: i64 = c.query_row(
        "SELECT count(DISTINCT sha256) FROM quality_checks",
        [],
        |r| r.get(0),
    )?;
    let mut outcomes =
        json!({"replaced": 0, "not-better": 0, "other-picture": 0, "unavailable": 0});
    {
        let mut s = c.prepare("SELECT outcome, count(*) FROM quality_checks GROUP BY outcome")?;
        let rows = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (outcome, count) = row?;
            outcomes[outcome] = json!(count);
        }
    }
    let copy = |r: &rusqlite::Row, at: usize| -> rusqlite::Result<Value> {
        let path: Option<String> = r.get(at + 3)?;
        Ok(match path {
            None => Value::Null,
            Some(path) => json!({
                "width": r.get::<_, i64>(at)?,
                "height": r.get::<_, i64>(at + 1)?,
                "bytes": r.get::<_, i64>(at + 2)?,
                "extension": Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase(),
            }),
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
        "pictures": pictures + replaced,
        "compared": compared,
        "outcomes": outcomes,
        "recent": recent,
    }))
}

#[cfg(test)]
mod tests;
