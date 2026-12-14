//! Removing a favorite's file from the library, and from the site before a library delete.

use super::*;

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

pub(crate) fn site_hash(site: &Site) -> String {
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
            crate::boorus::access::favorite(db, &Transport::default(), site, &id, false).await?;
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
