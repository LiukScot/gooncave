//! Tagging files with the loaded model.

use super::*;

pub(super) async fn tag(
    db: &Database,
    model: Arc<std::sync::Mutex<Model>>,
    file: &File,
) -> Result<Vec<wd14_model::Tag>> {
    let path = db
        .library()
        .resolve_file(Path::new(&file.folder), Path::new(&file.path))?;
    let metadata = tokio::fs::metadata(&path).await?;
    if i64::try_from(metadata.len()).ok() != Some(file.size)
        || crate::library::iso_millis(metadata.modified()?) != file.mtime
    {
        return Err(Error::Remote(
            "A file changed before tagging. It will be tagged after the library scan.".into(),
        ));
    }
    let kind = match file.kind.as_str() {
        "VIDEO" => crate::media::MediaKind::Video,
        "IMAGE" => crate::media::MediaKind::Image,
        _ => {
            return Err(Error::Invalid(
                "This media type cannot be tagged. Add tags by hand in Gallery.".into(),
            ))
        }
    };
    let bytes = crate::media::tagging_image(&path, kind, file.duration_ms).await?;
    let after = tokio::fs::metadata(&path).await?;
    if after.len() != metadata.len() || after.modified()? != metadata.modified()? {
        return Err(Error::Remote(
            "A file changed while preparing its tags. Refresh the library to retry.".into(),
        ));
    }
    let tags = tokio::task::spawn_blocking(move || {
        model
            .lock()
            .map_err(|_| {
                Error::Storage("WD14 model lock failed. Restart the app to retry.".into())
            })?
            .tag(&bytes)
    })
    .await
    .map_err(|e| Error::Storage(format!("WD14 inference stopped: {e}")))??;
    let after = tokio::fs::metadata(&path).await?;
    if after.len() != metadata.len() || after.modified()? != metadata.modified()? {
        return Err(Error::Remote(
            "A file changed during tagging. Refresh the library to retry.".into(),
        ));
    }
    Ok(tags)
}

pub(super) const MODEL_IDLE: Duration = Duration::from_secs(60);

pub(super) async fn process(db: &Database, generation: u64) -> Result<()> {
    let directory: PathBuf = db.library().models.join("wd14").join(REVISION);
    let mut cancellation = db.wd14.cancel.subscribe();
    tokio::select! {
        biased;
        _=cancellation.wait_for(|n|*n!=generation)=>return Ok(()),
        result=download(db,&directory)=>result?,
    }
    if *cancellation.borrow() != generation {
        return Ok(());
    }
    // Loaded while files wait for tags: an idle model would hold hundreds of megabytes.
    let mut model: Option<Arc<std::sync::Mutex<Model>>> = None;
    // A scan adds files a few at a time; keeping the model a minute spares a reload for each.
    let mut idle_since = None;
    let mut failed = Vec::new();
    let mut last_error = None;
    loop {
        if *db.wd14.cancel.borrow() != generation {
            return Ok(());
        }
        let earlier = std::mem::take(&mut failed);
        let next;
        (failed, next) = db
            .call(move |c| {
                let failed = wd14_store::still_untagged(c, &earlier)?;
                let next = wd14_store::pending(c, &failed, crate::media::unreadable_extensions())?;
                Ok((failed, next))
            })
            .await?;
        if failed.is_empty() {
            last_error = None;
        }
        *db.wd14.progress.lock().await = json!({"state":if next.is_some(){"tagging"}else if failed.is_empty(){"ready"}else{"failed"},"downloadedBytes":wd14_model::model_bytes(),"failed":failed.len(),"error":last_error});
        let Some(file) = next else {
            let idle = *idle_since.get_or_insert_with(tokio::time::Instant::now);
            if idle.elapsed() >= MODEL_IDLE && model.take().is_some() {
                crate::sync::release_freed_memory();
            }
            tokio::select! {
                _=cancellation.wait_for(|n|*n!=generation)=>return Ok(()),
                _=tokio::time::sleep(Duration::from_secs(10))=>{},
            }
            continue;
        };
        idle_since = None;
        let sha = file.sha256.clone();
        let cached = db.call(move |c| wd14_store::cached(c, &sha)).await?;
        let result = match cached {
            Some(tags) => Ok(tags),
            None => {
                let loaded = match &model {
                    Some(loaded) => loaded.clone(),
                    None => {
                        *db.wd14.progress.lock().await = json!({"state":"loading","downloadedBytes":wd14_model::model_bytes(),"failed":failed.len(),"error":last_error});
                        let directory = directory.clone();
                        let loaded = tokio::task::spawn_blocking(move || Model::load(&directory))
                            .await
                            .map_err(|e| Error::Storage(e.to_string()))??;
                        model
                            .insert(Arc::new(std::sync::Mutex::new(loaded)))
                            .clone()
                    }
                };
                tag(db, loaded, &file).await
            }
        };
        match result {
            Ok(tags) => {
                if !finish(db, generation, &file, tags).await? {
                    if *db.wd14.cancel.borrow() != generation {
                        return Ok(());
                    }
                    failed.push(file.id);
                    last_error = Some("A file changed during tagging. Turn tagging off and on after the next library scan to retry.".to_owned());
                }
            }
            Err(error) => {
                let name = Path::new(&file.path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("this file");
                last_error = Some(format!("Could not tag {name}. {error} Check the file in Gallery, then turn tagging off and on to retry."));
                failed.push(file.id);
            }
        }
        if failed.len() >= 100 {
            return Err(Error::Remote("Tagging stopped after 100 unreadable files. Check the files and turn tagging on to retry.".into()));
        }
    }
}

pub(super) async fn finish(
    db: &Database,
    generation: u64,
    snapshot: &File,
    tags: Vec<wd14_model::Tag>,
) -> Result<bool> {
    let _guard = db.wd14.control.lock().await;
    if *db.wd14.cancel.borrow() != generation {
        return Ok(false);
    }
    let snapshot = snapshot.clone();
    db.call(move |c| {
        if !wd14_store::enabled(c)? {
            return Ok(false);
        }
        wd14_store::apply(c, &snapshot, &tags)
    })
    .await
}
