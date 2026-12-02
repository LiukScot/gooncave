use crate::{
    booru_engines as engines, booru_favorites as remote,
    booru_http::Transport,
    boorus::{self, Site},
    db::{Database, OWNER_ID},
    library::{self, NOW},
    media, Error, Result,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{future::Future, path::Path};
use tokio::io::AsyncWriteExt;
const MAX_DOWNLOAD: u64 = 500 * 1024 * 1024;
/// Moves favorites saved under a site's own id to the preset key the site now has, since lookups
/// use that key. A favorite saved under both keys keeps the preset one, pointing at whichever copy is in the
/// library; the other download stays there for the duplicate finder.
pub(crate) const ADOPT_PRESET_KEYS: &str = "
    UPDATE favorite_items SET file_path = (SELECT b.file_path FROM favorite_items b
        JOIN user_booru_sites s ON s.id = b.provider AND s.user_id = b.user_id
        WHERE s.preset_key = favorite_items.provider AND b.user_id = favorite_items.user_id
          AND b.remote_id = favorite_items.remote_id AND b.file_path IN (SELECT path FROM files))
    WHERE file_path NOT IN (SELECT path FROM files) AND EXISTS (SELECT 1 FROM favorite_items b
        JOIN user_booru_sites s ON s.id = b.provider AND s.user_id = b.user_id
        WHERE s.preset_key = favorite_items.provider AND b.user_id = favorite_items.user_id
          AND b.remote_id = favorite_items.remote_id AND b.file_path IN (SELECT path FROM files));
    DELETE FROM favorite_items WHERE EXISTS (SELECT 1 FROM user_booru_sites s
        WHERE s.id = favorite_items.provider AND s.user_id = favorite_items.user_id AND s.preset_key IS NOT NULL
          AND EXISTS (SELECT 1 FROM favorite_items k WHERE k.user_id = favorite_items.user_id
            AND k.provider = s.preset_key AND k.remote_id = favorite_items.remote_id));
    UPDATE favorite_items SET provider = (SELECT s.preset_key FROM user_booru_sites s
        WHERE s.id = favorite_items.provider AND s.user_id = favorite_items.user_id)
    WHERE EXISTS (SELECT 1 FROM user_booru_sites s
        WHERE s.id = favorite_items.provider AND s.user_id = favorite_items.user_id AND s.preset_key IS NOT NULL);";

/// The site's own facts about a post, as JSON text for `favorite_items.site_info`.
/// `None` when the post carries none of them.
fn site_info(site: &Site, post: &Value) -> Option<String> {
    let mut info = serde_json::Map::new();
    for (key, field) in [
        ("uploader", "uploader"),
        ("postedAt", "createdAt"),
        ("rating", "rating"),
        ("score", "score"),
        ("favorites", "favCount"),
    ] {
        if !post[field].is_null() {
            info.insert(key.into(), post[field].clone());
        }
    }
    if info.is_empty() {
        return None;
    }
    info.insert("engine".into(), json!(site.engine));
    Some(Value::Object(info).to_string())
}
/// The library file of a favorite and the site key it is saved under. Another device may have
/// saved the same post under a site key this device does not use, so the post's address also
/// matches when this device's key has no row.
async fn saved(
    db: &Database,
    site: &Site,
    id: &str,
) -> Result<Option<(String, String, bool, String)>> {
    let provider = remote::provider(site);
    let source = engines::post_url(site, id)?;
    let id = id.to_owned();
    const FOUND: &str = "SELECT files.id,files.path,files.location_type='REMOTE',fav.provider FROM favorite_items fav JOIN files ON files.path=fav.file_path JOIN library_folders folders ON folders.id=files.folder_id WHERE fav.user_id=?1 AND fav.remote_id=?3";
    db.call(move |c| {
        let row = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
        // The source match has no index, so it runs only when the indexed key match misses.
        match c
            .query_row(
                &format!("{FOUND} AND fav.provider=?2"),
                params![OWNER_ID, provider, id],
                row,
            )
            .optional()?
        {
            Some(found) => Ok(Some(found)),
            None => Ok(c
                .query_row(
                    &format!("{FOUND} AND fav.source_url=?2 LIMIT 1"),
                    params![OWNER_ID, source, id],
                    row,
                )
                .optional()?),
        }
    })
    .await
}
/// A favorite whose file is in the library.
pub(crate) struct Imported<'a> {
    pub file_id: String,
    /// Whether this import downloaded it.
    pub added: bool,
    /// `favorites.writes`, so the caller can finish before another change.
    pub writes: tokio::sync::MutexGuard<'a, ()>,
}

/// Saves the favorite's file unless the library has it. Takes `favorites.writes` itself, but not
/// while the file downloads: that can take minutes, and every other change would wait. So
/// `wanted` says, before and after the download, whether the favorite is still one. `None` when
/// it no longer is.
pub(crate) async fn import<'a, F: Future<Output = Result<bool>>>(
    db: &'a Database,
    t: &Transport,
    site: &Site,
    id: &str,
    post: Option<Value>,
    wanted: impl Fn() -> F,
) -> Result<Option<Imported<'a>>> {
    let mut downloaded = None;
    loop {
        let writes = db.favorites.writes.lock().await;
        let (file_id, added) = match existing(db, site, id, post.as_ref()).await? {
            Some(file_id) => (file_id, false),
            None if !wanted().await? => return Ok(None),
            None => match downloaded.take() {
                Some(download) => (save(db, site, id, download).await?, true),
                None => {
                    drop(writes);
                    downloaded = Some(fetch(db, t, site, id, post.clone()).await?);
                    continue;
                }
            },
        };
        return Ok(Some(Imported {
            file_id,
            added,
            writes,
        }));
    }
}

/// The library file of a favorite, updated with what `post` says. A file whose original is not
/// on this device counts: the originals worker decides whether to bring it.
async fn existing(
    db: &Database,
    site: &Site,
    id: &str,
    post: Option<&Value>,
) -> Result<Option<String>> {
    if let Some((file_id, path, remote, key)) = saved(db, site, id).await? {
        let provider = remote::provider(site);
        if key != provider {
            // Keep the favorite's date so it does not show up as new.
            let id = id.to_owned();
            db.call(move |c| {
                c.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,source_url,file_url,created_at,updated_at) SELECT user_id,?2,remote_id,file_path,source_url,file_url,created_at,{NOW} FROM favorite_items WHERE user_id=?1 AND provider=?3 AND remote_id=?4 ON CONFLICT(user_id,provider,remote_id) DO NOTHING"), params![OWNER_ID, provider, key, id])?;
                Ok(())
            }).await?;
        }
        // Every full sync passes through here with the page's posts, which is how files
        // saved before the site info existed get theirs, with no request of their own.
        if let Some(info) = post.and_then(|post| site_info(site, post)) {
            let (id, provider) = (id.to_owned(), remote::provider(site));
            db.call(move |c| {
                c.execute("UPDATE favorite_items SET site_info=?4 WHERE user_id=?1 AND provider=?2 AND remote_id=?3 AND site_info IS NOT ?4", params![OWNER_ID, provider, id, info])?;
                Ok(())
            })
            .await?;
        }
        if let Some(post) = post.cloned() {
            let (file, id, provider) = (file_id.clone(), id.to_owned(), remote::provider(site));
            db.call(move |c| {
                Ok(crate::files::save_relations(
                    c, &file, &provider, &id, &post,
                )?)
            })
            .await?;
        }
        if remote {
            return Ok(Some(file_id));
        }
        let path = db
            .library()
            .resolve_file(&db.library().root, Path::new(&path))?;
        if tokio::fs::try_exists(path).await? {
            return Ok(Some(file_id));
        }
    }
    Ok(None)
}
const UNAVAILABLE: &str = "The favorite post is unavailable on the site. It may have been deleted.";
const NO_FILE: &str =
    "This favorite has no downloadable file. Open its original post to check availability.";
const NO_EXTENSION: &str = "The site returned a file without a supported extension.";
const NOT_MEDIA: &str = "This favorite is not a picture or a video";

/// Whether `error` is one no later sync can fix: the post is gone, or its file is not media.
pub(crate) fn cannot_save(error: &Error) -> bool {
    matches!(error, Error::Remote(message)
        if [UNAVAILABLE, NO_FILE, NO_EXTENSION, NOT_MEDIA].iter().any(|m| message.starts_with(m)))
}

const MISMATCH: &str = "The downloaded favorite does not contain the expected media. Retry after checking the original post.";

/// Where a favorite's file comes from and where it goes in the library.
pub(crate) struct Plan {
    post: Value,
    raw: String,
    pub url: reqwest::Url,
    pub extension: String,
    kind: media::MediaKind,
    root: std::path::PathBuf,
    pub target: std::path::PathBuf,
}

/// The kind and library paths of a favorite's file with `extension`.
fn placement(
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
    save(db, site, id, download).await
}

/// What [`fetch`] got from the site, for [`save`]. Dropping it removes the downloaded file.
pub(crate) struct Download {
    plan: Plan,
    /// The post with the category of each tag.
    tagged: Value,
    /// `None` when the file was already in its place.
    part: Option<tempfile::TempPath>,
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
    let mut part = None;
    if !tokio::fs::try_exists(&plan.target).await? {
        let tmp = tempfile::Builder::new()
            .prefix(".favorite-")
            .tempfile_in(&plan.root)?;
        let mut file = tokio::fs::File::from_std(tmp.reopen()?);
        let mut response = t
            .download(plan.url.clone(), engines::headers(site, true)?)
            .await?;
        if response.content_length().is_some_and(|n| n > MAX_DOWNLOAD) {
            return Err(Error::Remote(
                "The favorite exceeds the 500 MiB download limit.".into(),
            ));
        }
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            Error::Remote("The favorite download was interrupted. Retry sync.".into())
        })? {
            size += chunk.len() as u64;
            if size > MAX_DOWNLOAD {
                return Err(Error::Remote(
                    "The favorite exceeds the 500 MiB download limit.".into(),
                ));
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

/// Adds a downloaded favorite to the library and records it. The caller holds
/// `favorites.writes` and has checked that it still is a favorite. Returns the file's id.
pub(crate) async fn save(
    db: &Database,
    site: &Site,
    id: &str,
    download: Download,
) -> Result<String> {
    let Download { plan, tagged, part } = download;
    let Plan {
        post,
        raw,
        kind,
        root,
        target,
        ..
    } = plan;
    let provider = remote::provider(site);
    if let Some(part) = part {
        // Another request may have saved the same favorite while this one downloaded it.
        if !tokio::fs::try_exists(&target).await? {
            part.persist_noclobber(&target)
                .map_err(|e| Error::Io(e.error))?;
        }
    }
    if !media::content_matches(&target, kind).await {
        return Err(Error::Storage(
            "The saved favorite is not valid media. Check the file in your library.".into(),
        ));
    }
    let root_text = root.to_string_lossy().to_string();
    let folder = db
        .call(move |c| {
            Ok(c.query_row(
                "SELECT id FROM library_folders WHERE path=?1 AND user_id=?2",
                params![root_text, OWNER_ID],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
        })
        .await?;
    let folder = match folder {
        Some(id) => id,
        None => {
            library::scan(db).await?;
            let root_text = root.to_string_lossy().to_string();
            db.call(move |c| {
                Ok(c.query_row(
                    "SELECT id FROM library_folders WHERE path=?1 AND user_id=?2",
                    params![root_text, OWNER_ID],
                    |r| r.get::<_, String>(0),
                )?)
            })
            .await?
        }
    };
    let metadata = tokio::fs::metadata(&target).await?;
    let scanned = library::process(
        db,
        &target,
        metadata.len() as i64,
        library::iso_millis(metadata.modified()?),
        None,
    )
    .await?;
    let no_thumbnail = scanned.thumb.is_none();
    let id = id.to_owned();
    let info = site_info(site, &post);
    let source = engines::post_url(site, &id)?;
    let path = target.to_string_lossy().to_string();
    let site_id = site.id.clone();
    let tag_source = source.clone();
    let file_id=db.call(move|c| {
        let tx=c.transaction()?;let file_id=library::upsert(&tx,&folder,&scanned)?;
        // The account was removed while this post downloaded: the file stays as a plain library
        // file, with nothing that names the removed site.
        let site_exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM user_booru_sites WHERE id=?1 AND user_id=?2)",params![site_id,OWNER_ID],|r|r.get(0))?;
        if !site_exists {tx.commit()?;return Ok(file_id);}
        tx.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,source_url,file_url,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,{NOW},{NOW}) ON CONFLICT(user_id,provider,remote_id) DO UPDATE SET file_path=excluded.file_path,source_url=excluded.source_url,file_url=excluded.file_url,updated_at=excluded.updated_at"),params![OWNER_ID,provider,id,path,source,raw])?;
        tx.execute("UPDATE favorite_items SET site_info=?4 WHERE user_id=?1 AND provider=?2 AND remote_id=?3",params![OWNER_ID,provider,id,info])?;
        crate::files::save_relations(&tx,&file_id,&provider,&id,&post)?;
        tx.commit()?;Ok(file_id)
    }).await?;
    if no_thumbnail {
        db.originals.favorite_wake.notify_one();
    }
    if tagged["tags"].is_array() {
        let (file, tag_site) = (file_id.clone(), site.clone());
        let written = db
            .call(move |c| match crate::source_store::any_file(c, &file)? {
                Some(snapshot) => {
                    crate::source_store::apply_tags(c, &snapshot, &tag_site, &tag_source, &tagged)
                }
                None => Ok(false),
            })
            .await;
        // The file is saved either way: a tag refresh can add the tags later.
        if let Err(error) = written {
            eprintln!(
                "[developer] The tags of a favorite from {} could not be saved: {error}",
                site.id
            );
        }
    }
    Ok(file_id)
}
pub(crate) async fn remove_local(db: &Database, site: &Site, id: &str) -> Result<bool> {
    let provider = remote::provider(site);
    let remote_id = id.to_owned();
    let source = engines::post_url(site, id)?;
    let mut removed = false;
    if let Some((file_id, path, _, _)) = saved(db, site, id).await? {
        let check_path = path.clone();
        let check_provider = provider.clone();
        let check_id = remote_id.clone();
        let check_source = source.clone();
        let shared=db.call(move|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM favorite_items WHERE user_id=?1 AND file_path=?2 AND NOT (remote_id=?4 AND (provider=?3 OR source_url IS ?5)))",params![OWNER_ID,check_path,check_provider,check_id,check_source],|r|r.get::<_,bool>(0))?)).await?;
        // Preserve copies moved out of the managed download location and files shared by favorites.
        // The file carries the name of the first site that downloaded it, which is not always the
        // site of the favorite removed last, so any favorite download counts.
        if !shared
            && Path::new(&path).parent() == Some(db.library().root.as_path())
            && Path::new(&path)
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("favorite-"))
        {
            let target = db
                .library()
                .resolve_file(&db.library().root, Path::new(&path))?;
            match tokio::fs::remove_file(target).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let orphans = db
                .call(move |c| crate::originals::forget_deleted(c, &[file_id]))
                .await?;
            library::remove_thumbnails(&db.library().thumbnails, orphans).await;
            removed = true;
        }
    }
    db.call(move |c| {
        c.execute(
            "DELETE FROM favorite_items WHERE user_id=?1 AND remote_id=?3 AND (provider=?2 OR source_url=?4)",
            params![OWNER_ID, provider, remote_id, source],
        )?;
        Ok(())
    })
    .await?;
    Ok(removed)
}

fn site_hash(site: &Site) -> String {
    Sha256::digest(site.id.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Removes the file at `path` from the favorites of every site with reverse sync on, and forgets
/// those favorites here so they are not removed twice. Other sites keep theirs.
pub(crate) async fn reverse_before_delete(db: &Database, path: &Path) -> Result<()> {
    let path = path.to_string_lossy().to_string();
    let lookup = path.clone();
    let items=db.call(move|c|{let mut s=c.prepare("SELECT provider,remote_id FROM favorite_items WHERE user_id=?1 AND file_path=?2 LIMIT 33")?;let rows=s.query_map(params![OWNER_ID,lookup],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;Ok(rows)}).await?;
    if items.len() > 32 {
        return Err(Error::Storage(
            "Too many favorite sources on this file. Check Accounts before deleting it.".into(),
        ));
    }
    if items.is_empty() {
        return Ok(());
    }
    let sites = boorus::sites(db).await?;
    for (provider, id) in items {
        if let Some(site) = sites
            .iter()
            .find(|s| remote::provider(s) == provider && s.public["siteReverseSyncEnabled"] == true)
        {
            remote::set(&Transport::default(), site, &id, false).await?;
            let (provider, id, path, site) =
                (provider.clone(), id.clone(), path.clone(), site.id.clone());
            db.call(move |c| {
                c.execute("DELETE FROM favorite_items WHERE user_id = ?1 AND provider = ?2 AND remote_id = ?3 AND file_path = ?4",
                    params![OWNER_ID, provider, id, path])?;
                crate::favorites::decline(c, &site, &id, true)
            })
            .await?;
        }
        db.favorites.mark_removed(provider, &id, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
