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

mod download;
mod removal;
pub(crate) use {download::*, removal::*};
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
                Some(download) => (save(db, site, id, download, true).await?, true),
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
                crate::files::save_relations(c, &file, &provider, &id, &post)?;
                crate::best_quality::assess(c, &file, &provider, &id, &post)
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
/// Adds a downloaded post to the library and, when `favorite`, records it as a favorite. The
/// caller holds `favorites.writes` and, for a favorite, has checked that it still is one.
/// Returns the file's id.
pub(crate) async fn save(
    db: &Database,
    site: &Site,
    id: &str,
    download: Download,
    favorite: bool,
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
    let sha = scanned.sha256.clone();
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
        if favorite {
        tx.execute(&format!("INSERT INTO favorite_items (user_id,provider,remote_id,file_path,source_url,file_url,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,{NOW},{NOW}) ON CONFLICT(user_id,provider,remote_id) DO UPDATE SET file_path=excluded.file_path,source_url=excluded.source_url,file_url=excluded.file_url,updated_at=excluded.updated_at"),params![OWNER_ID,provider,id,path,source,raw])?;
        tx.execute("UPDATE favorite_items SET site_info=?4 WHERE user_id=?1 AND provider=?2 AND remote_id=?3",params![OWNER_ID,provider,id,info])?;
        }
        crate::files::save_relations(&tx,&file_id,&provider,&id,&post)?;
        crate::best_quality::saved_from(&tx,&sha,&provider,&id,&post)?;
        library::date_from_favorites(&tx,&sha)?;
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

#[cfg(test)]
mod tests;
