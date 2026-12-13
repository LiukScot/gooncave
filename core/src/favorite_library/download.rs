//! Finding, downloading and placing a favorite's file before it is saved.

use super::*;

pub(super) const UNAVAILABLE: &str =
    "The favorite post is unavailable on the site. It may have been deleted.";
pub(super) const NO_FILE: &str =
    "This favorite has no downloadable file. Open its original post to check availability.";
pub(super) const NO_EXTENSION: &str = "The site returned a file without a supported extension.";
pub(super) const NOT_MEDIA: &str = "This favorite is not a picture or a video";

/// Whether `error` is one no later sync can fix: the post is gone, or its file is not media.
pub(crate) fn cannot_save(error: &Error) -> bool {
    matches!(error, Error::Remote(message)
        if [UNAVAILABLE, NO_FILE, NO_EXTENSION, NOT_MEDIA].iter().any(|m| message.starts_with(m)))
}

/// The start of the name of a favorite's file while it downloads into the library folder; the
/// library scan leaves such files out.
pub(crate) const PART_PREFIX: &str = ".favorite-";

/// How long a download's file may go unwritten before it counts as left behind by a download that
/// stopped without removing it, as when the app is closed: a download ends after 25 s without data.
const ABANDONED_AFTER: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Whether the file `name`, last written at `modified`, is a favorite's file that a download left
/// behind. An iPhone transfer, named after the file's hash, is adopted when it ends and is kept.
pub(crate) fn abandoned_part(name: &str, modified: std::time::SystemTime) -> bool {
    let Some(rest) = name.strip_prefix(PART_PREFIX) else {
        return false;
    };
    let stem = rest.split('.').next().unwrap_or("");
    let transfer = stem.len() == 64 && stem.bytes().all(|b| b.is_ascii_hexdigit());
    !transfer && modified.elapsed().is_ok_and(|age| age > ABANDONED_AFTER)
}

/// Room a download leaves on the disk: the system and other apps need some to keep working.
pub(crate) const FREE_SPACE_MARGIN: u64 = 1 << 30;
/// Bytes downloaded between two looks at the free space.
const SPACE_CHECK_EVERY: u64 = 64 << 20;
/// How much more than the size it gives a site may send: a site may count a file in round
/// kilobytes.
const SIZE_TOLERANCE: f64 = 0.1;
pub(super) const TOO_LARGE: &str =
    "The site sent more than the size it gives for this favorite. Retry after checking the original post.";
pub(super) const DISK_FULL: &str =
    "The disk is almost full, so the favorite download stopped. Free some space and sync again.";

/// Bytes free for this app on the disk that holds `dir`; `None` where it cannot be read.
pub(crate) fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        rustix::fs::statvfs(dir)
            .map_err(|error| {
                eprintln!("[developer] Cannot read the free space of the library disk: {error}");
            })
            .ok()
            .map(|s| s.f_bavail.saturating_mul(s.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// The most bytes a site may send for a file it says has `announced` bytes.
pub(super) fn download_limit(announced: Option<u64>) -> Option<u64> {
    announced.map(|bytes| bytes + (bytes as f64 * SIZE_TOLERANCE).ceil() as u64)
}

pub(super) const MISMATCH: &str = "The downloaded favorite does not contain the expected media. Retry after checking the original post.";

/// Where a favorite's file comes from and where it goes in the library.
pub(crate) struct Plan {
    pub(super) post: Value,
    pub(super) raw: String,
    pub url: reqwest::Url,
    pub extension: String,
    pub(super) kind: media::MediaKind,
    pub(super) root: std::path::PathBuf,
    pub target: std::path::PathBuf,
}

/// The kind and library paths of a favorite's file with `extension`.
pub(super) fn placement(
    db: &Database,
    site: &Site,
    id: &str,
    extension: &str,
) -> Result<(media::MediaKind, std::path::PathBuf, std::path::PathBuf)> {
    let kind = media::detect_kind(Path::new(&format!("file.{extension}"))).ok_or_else(|| {
        Error::Remote(format!(
            "{NOT_MEDIA} (.{extension}), so GoonCave does not save it."
        ))
    })?;
    let name = format!("favorite-{}-{id}.{extension}", site_hash(site));
    let root = db.library().resolve_folder(&db.library().root)?;
    let target = db.library().resolve_file(&root, &root.join(name))?;
    Ok((kind, root, target))
}

/// Looks up the favorite's post, unless `post` already has its file address, and decides where
/// its file goes.
pub(crate) async fn plan(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    post: Option<Value>,
) -> Result<Plan> {
    let post = match post.filter(|p| p["fileUrl"].is_string()) {
        Some(p) => p,
        None => engines::single(t, site, id)
            .await?
            .ok_or_else(|| Error::Remote(UNAVAILABLE.into()))?,
    };
    let raw = post["fileUrl"]
        .as_str()
        .ok_or_else(|| Error::Remote(NO_FILE.into()))?
        .to_owned();
    let url = t.media_url(&raw)?;
    let extension = Path::new(url.path())
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| Error::Remote(NO_EXTENSION.into()))?;
    let (kind, root, target) = placement(db, site, id, &extension)?;
    Ok(Plan {
        post,
        raw,
        url,
        extension,
        kind,
        root,
        target,
    })
}

/// Saves a favorite's file that was downloaded to `part` apart from this process, then records the
/// favorite like [`download`]. `part` is moved into the library; the caller removes it on failure.
pub(crate) async fn adopt(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    part: &Path,
) -> Result<String> {
    let extension = part
        .extension()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::Remote(NO_EXTENSION.into()))?;
    let (kind, _, target) = placement(db, site, id, extension)?;
    if tokio::fs::try_exists(&target).await? {
        tokio::fs::remove_file(part).await?;
    } else {
        if !media::content_matches(part, kind).await {
            return Err(Error::Remote(MISMATCH.into()));
        }
        tokio::fs::rename(part, &target).await?;
    }
    let download = fetch(db, t, site, id, None).await?;
    save(db, site, id, download, true).await
}

/// What [`fetch`] got from the site, for [`save`]. Dropping it removes the downloaded file.
pub(crate) struct Download {
    pub(super) plan: Plan,
    /// The post with the category of each tag.
    pub(super) tagged: Value,
    /// `None` when the file was already in its place.
    pub(super) part: Option<tempfile::TempPath>,
}

impl Download {
    /// The downloaded file, wherever it waits.
    pub(crate) fn file(&self) -> &Path {
        self.part.as_deref().unwrap_or(&self.plan.target)
    }

    /// The extension of the site's file, which the downloaded file also has.
    pub(crate) fn extension(&self) -> &str {
        &self.plan.extension
    }
}

/// Downloads the favorite's file from the site next to its place in the library. It changes
/// nothing there, so it needs no lock.
pub(crate) async fn fetch(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    post: Option<Value>,
) -> Result<Download> {
    let plan = plan(db, t, site, id, post).await?;
    fetch_planned(db, t, site, id, plan).await
}

/// Downloads the post's file as a better copy of a library file. The library may hold a file at
/// the post's place already, often the very file being replaced, so the copy gets a free name.
pub(crate) async fn fetch_replacement(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    post: Value,
) -> Result<Download> {
    let mut plan = plan(db, t, site, id, Some(post)).await?;
    let mut n = 2;
    while tokio::fs::try_exists(&plan.target).await? {
        let name = format!("favorite-{}-{id}-{n}.{}", site_hash(site), plan.extension);
        plan.target = db
            .library()
            .resolve_file(&plan.root, &plan.root.join(name))?;
        n += 1;
    }
    fetch_planned(db, t, site, id, plan).await
}

async fn fetch_planned(
    db: &Database,
    t: &Transport,
    site: &Site,
    id: &str,
    plan: Plan,
) -> Result<Download> {
    let mut part = None;
    if !tokio::fs::try_exists(&plan.target).await? {
        let tmp = tempfile::Builder::new()
            .prefix(PART_PREFIX)
            // AVFoundation on iPhone opens a video by its extension.
            .suffix(&format!(".{}", plan.extension))
            .tempfile_in(&plan.root)?;
        let mut file = tokio::fs::File::from_std(tmp.reopen()?);
        let mut response = t
            .download(plan.url.clone(), engines::headers(site, true)?)
            .await?;
        // No fixed limit: a site that sends more than it says, or a disk that fills, stops it.
        let limit = download_limit(
            plan.post["fileSize"]
                .as_f64()
                .filter(|n| *n >= 1.0)
                .map(|n| n as u64),
        );
        if response
            .content_length()
            .is_some_and(|n| limit.is_some_and(|limit| n > limit))
        {
            return Err(Error::Remote(TOO_LARGE.into()));
        }
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            Error::Remote("The favorite download was interrupted. Retry sync.".into())
        })? {
            let before = size;
            size += chunk.len() as u64;
            if limit.is_some_and(|limit| size > limit) {
                return Err(Error::Remote(TOO_LARGE.into()));
            }
            if (before == 0 || before / SPACE_CHECK_EVERY != size / SPACE_CHECK_EVERY)
                && free_space(&plan.root).is_some_and(|free| free < FREE_SPACE_MARGIN)
            {
                return Err(Error::Remote(DISK_FULL.into()));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        if !media::content_matches(tmp.path(), plan.kind).await {
            return Err(Error::Remote(MISMATCH.into()));
        }
        part = Some(tmp.into_temp_path());
    }
    // Tags go through the one writer every site's tags use: categories, the vocabulary, the
    // tags no file should carry.
    let mut tagged = plan.post.clone();
    if let Err(error) = crate::explore::with_categories(t, site, id, &mut tagged).await {
        eprintln!("[developer] {} gave no tag categories for a favorite, so its tags are saved as general until the tag refresh after the next favorites sync: {error}", site.id);
        crate::site_tags::mark(db, &site.id);
    }
    Ok(Download { plan, tagged, part })
}
