//! Downloading the WD14 model from an allowed host.

use super::*;

pub(super) fn permitted_download(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            host == "huggingface.co"
                || host == "hf.co"
                || host.ends_with(".huggingface.co")
                || host.ends_with(".hf.co")
                // The iPhone model is a GitHub release asset, served from these hosts.
                || cfg!(target_os = "ios")
                    && matches!(
                        host,
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
        })
}

pub(super) async fn download(db: &Database, directory: &Path) -> Result<()> {
    tokio::fs::create_dir_all(directory).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30 * 60))
        .read_timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || !permitted_download(attempt.url()) {
                attempt.error("WD14 download redirected outside its model host")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| Error::Remote(format!("Cannot start the WD14 download: {e}")))?;
    let mut downloaded = 0u64;
    for artifact in ARTIFACTS {
        let (size, expected) = (artifact.size, artifact.sha256);
        let destination = directory.join(artifact.path);
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let check = destination.clone();
        let valid = tokio::task::spawn_blocking(move || wd14_model::verify(&check, size, expected))
            .await
            .map_err(|e| Error::Storage(e.to_string()))?
            .is_ok();
        if valid {
            downloaded += size;
            continue;
        }
        let temporary = tempfile::NamedTempFile::new_in(directory)?;
        let mut file = tokio::fs::File::from_std(temporary.reopen()?);
        let response = client.get(artifact.url()).send().await.and_then(reqwest::Response::error_for_status)
            .map_err(|e|Error::Remote(format!("WD14 could not download. Check your connection and enable tagging to retry. {e}")))?;
        if response.content_length().is_some_and(|n| n != size) {
            return Err(Error::Remote(
                "WD14 returned an unexpected download size. Retry later.".into(),
            ));
        }
        let mut stream = response.bytes_stream();
        let mut received = 0u64;
        let mut hash = Sha256::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                Error::Remote(format!(
                    "WD14 download stopped. Enable tagging to retry. {e}"
                ))
            })?;
            received += chunk.len() as u64;
            if received > size {
                return Err(Error::Remote(
                    "WD14 download exceeded its expected size.".into(),
                ));
            }
            hash.update(&chunk);
            file.write_all(&chunk).await?;
            *db.wd14.progress.lock().await = json!({"state":"downloading","downloadedBytes":downloaded+received,"failed":0,"error":null});
        }
        let actual = hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        if received != size || actual != expected {
            return Err(Error::Remote(
                "WD14 download failed verification. Enable tagging to retry.".into(),
            ));
        }
        file.sync_all().await?;
        drop(file);
        temporary.persist(&destination).map_err(|e| {
            Error::Storage(format!(
                "Cannot save WD14. Check free space and folder permissions. {e}"
            ))
        })?;
        downloaded += size;
    }
    Ok(())
}
