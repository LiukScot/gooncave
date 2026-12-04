//! Still and motion thumbnails.

use super::*;

/// Where a video's thumbnail frame is taken, in seconds: the middle, so a dark intro does not
/// become the tile. None for a picture or a video under a second, where seeking, even to zero,
/// can discard the only frame.
pub(crate) fn thumbnail_seek(kind: MediaKind, duration_ms: Option<i64>) -> Option<f64> {
    duration_ms
        .filter(|duration| kind == MediaKind::Video && *duration > 1000)
        .map(|duration| duration as f64 / 2000.0)
}

/// Where a video's thumbnail frame is taken: the middle (see [`thumbnail_seek`]), unless that frame
/// is one flat colour, as in a fade or a title card; then the first of a few other points that is
/// not. None when [`thumbnail_seek`] is.
pub(crate) async fn thumbnail_frame(
    path: &Path,
    kind: MediaKind,
    duration_ms: Option<i64>,
) -> Option<f64> {
    let middle = thumbnail_seek(kind, duration_ms)?;
    for share in [1.0, 0.5, 1.5, 0.2, 1.8] {
        let seek = middle * share;
        match signature_frame(path, kind, FLAT_SAMPLE_SIZE, Some(seek)).await {
            Ok(samples) if !flat(&samples) => return Some(seek),
            Ok(_) => {}
            Err(error) => {
                eprintln!("[developer] Cannot sample a video frame for its thumbnail: {error}");
                break;
            }
        }
    }
    Some(middle)
}

pub(super) const FLAT_SAMPLE_SIZE: u32 = 16;

/// Whether gray samples show one colour: nearly all of them sit next to the middle value, so a
/// small logo in a corner does not count as a picture.
pub(super) fn flat(samples: &[u8]) -> bool {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let Some(&median) = sorted.get(sorted.len() / 2) else {
        return true;
    };
    let near = sorted.iter().filter(|&&s| s.abs_diff(median) <= 10).count();
    near * 100 >= sorted.len() * 95
}

/// Writes the grid thumbnail into `directory`, named from `hint` and the rule that produced it.
/// Without `motion`, a GIF gets only its poster; its tile asks for the video.
pub async fn thumbnail(
    path: &Path,
    kind: MediaKind,
    probe: Probe,
    directory: &Path,
    hint: &str,
    motion: bool,
) -> Result<PathBuf> {
    tokio::fs::create_dir_all(directory).await?;
    let crop = kind == MediaKind::Image && is_strip(probe.width, probe.height);
    let decoder = crate::decoder::get();
    let animated = kind == MediaKind::Image && is_gif(path);
    let seek = thumbnail_frame(path, kind, probe.duration_ms).await;
    let name = format!(
        "{hint}{}",
        if animated {
            MOTION_POSTER_SUFFIX
        } else if crop {
            CROPPED_THUMB_SUFFIX
        } else if seek.is_some() {
            PICKED_THUMB_SUFFIX
        } else {
            ".jpg"
        }
    );
    let target = directory.join(&name);
    let partial = directory.join(format!(".partial-{}-{name}", uuid::Uuid::new_v4()));
    if let Some(decoder) = decoder {
        let source = path.to_owned();
        let bytes = crate::decoder::call(decoder, move |decoder| {
            crate::decoder::thumbnail(decoder, &source, kind, probe, crop, seek)
        })
        .await?;
        if let Err(error) = tokio::fs::write(&partial, bytes).await {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(error.into());
        }
    } else {
        let input = Input::open(path).await?;
        let filter = with_orientation(kind, path, thumbnail_fit(crop));
        let mut arguments: Vec<&std::ffi::OsStr> =
            vec!["-v".as_ref(), "error".as_ref(), "-y".as_ref()];
        // Videos keep their recorded rotation; photos get the EXIF one from `filter`.
        if kind == MediaKind::Image {
            arguments.push("-noautorotate".as_ref());
        }
        let seek = seek.map(|seconds| seconds.to_string());
        if let Some(seek) = &seek {
            arguments.extend::<[&std::ffi::OsStr; 2]>(["-ss".as_ref(), seek.as_ref()]);
        }
        arguments.extend::<[&std::ffi::OsStr; 6]>([
            "-i".as_ref(),
            input.arg(),
            "-vf".as_ref(),
            filter.as_ref(),
            "-frames:v".as_ref(),
            "1".as_ref(),
        ]);
        arguments.extend::<[&std::ffi::OsStr; 4]>([
            "-q:v".as_ref(),
            "5".as_ref(),
            "-f".as_ref(),
            "mjpeg".as_ref(),
        ]);
        arguments.push(partial.as_os_str());
        if let Err(error) = run("ffmpeg", &arguments, &input).await {
            let _ = tokio::fs::remove_file(&partial).await;
            return Err(error);
        }
        if tokio::fs::metadata(&partial).await?.len() == 0 {
            tokio::fs::remove_file(&partial).await?;
            return Err(Error::Storage("No thumbnail frame could be decoded".into()));
        }
    }
    let target = if let Some(motion_name) = motion_thumbnail_name(&name).filter(|_| motion) {
        let video = directory.join(&motion_name);
        let pending = directory.join(format!(".partial-{}-{motion_name}", uuid::Uuid::new_v4()));
        let encoded = async {
            encode_motion(path, &pending, crop).await?;
            tokio::fs::rename(&pending, video).await?;
            Ok::<(), Error>(())
        }
        .await;
        if let Err(error) = encoded {
            eprintln!("[developer] Cannot encode animated thumbnail: {error}");
            let _ = tokio::fs::remove_file(&pending).await;
            directory.join(format!("{hint}.jpg"))
        } else {
            target
        }
    } else {
        target
    };
    tokio::fs::rename(&partial, &target).await?;
    Ok(target)
}

pub(super) fn thumbnail_fit(crop: bool) -> String {
    if crop {
        let tallest = thumb_tallest();
        format!("scale={THUMB_BOX}:{tallest}:force_original_aspect_ratio=increase,crop={THUMB_BOX}:{tallest}:(iw-{THUMB_BOX})/2:0")
    } else {
        format!("scale={THUMB_BOX}:{THUMB_BOX}:force_original_aspect_ratio=decrease")
    }
}

pub(crate) async fn encode_motion(path: &Path, target: &Path, crop: bool) -> Result<()> {
    if let Some(decoder) = crate::decoder::get() {
        let source = path.to_owned();
        let work = tempfile::tempdir_in(
            target
                .parent()
                .ok_or_else(|| Error::Storage("Missing preview directory".into()))?,
        )?;
        let work = crate::decoder::call(decoder, move |decoder| {
            decoder.motion(&source, &work.path().join("preview.mp4"), crop)?;
            Ok(work)
        })
        .await?;
        tokio::fs::rename(work.path().join("preview.mp4"), target).await?;
    } else {
        let input = Input::open(path).await?;
        let filter = format!(
            "{},fps=15,pad=ceil(iw/2)*2:ceil(ih/2)*2",
            thumbnail_fit(crop)
        );
        let max_frames = ANIMATED_THUMB_MAX_FRAMES.to_string();
        let arguments: &[&std::ffi::OsStr] = &[
            "-v".as_ref(),
            "error".as_ref(),
            "-y".as_ref(),
            "-noautorotate".as_ref(),
            "-i".as_ref(),
            input.arg(),
            "-vf".as_ref(),
            filter.as_ref(),
            "-frames:v".as_ref(),
            max_frames.as_ref(),
            "-an".as_ref(),
            "-c:v".as_ref(),
            "libvpx-vp9".as_ref(),
            "-deadline".as_ref(),
            "realtime".as_ref(),
            "-cpu-used".as_ref(),
            "5".as_ref(),
            "-threads".as_ref(),
            "2".as_ref(),
            "-pix_fmt".as_ref(),
            "yuv420p".as_ref(),
            target.as_os_str(),
        ];
        run("ffmpeg", arguments, &input).await?;
    }
    if tokio::fs::metadata(target).await?.len() == 0 {
        return Err(Error::Storage(
            "No animated thumbnail frames could be decoded".into(),
        ));
    }
    Ok(())
}
