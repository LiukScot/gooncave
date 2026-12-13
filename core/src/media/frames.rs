//! Frames for tagging, source lookups, duplicate signatures and the average hash.

use super::*;

/// A still PNG for automatic tagging, bounded to 2048 pixels on each side.
pub(crate) async fn tagging_image(
    path: &Path,
    kind: MediaKind,
    duration_ms: Option<i64>,
) -> Result<Vec<u8>> {
    // Seeking past the end of a clip shorter than a second yields no frame at all.
    let seek = kind == MediaKind::Video && duration_ms.is_none_or(|duration| duration > 1000);
    if let Some(decoder) = crate::decoder::get() {
        let path = path.to_owned();
        let bytes = crate::decoder::call(decoder, move |decoder| {
            crate::decoder::png(decoder, &path, kind, seek.then_some(1.0), 2048)
        })
        .await?;
        return bounded_tagging_image(bytes);
    }
    let input = Input::open(path).await?;
    let filter = with_orientation(kind, path,
        "scale=w='min(2048,iw)':h='min(2048,ih)':force_original_aspect_ratio=decrease:flags=lanczos,format=rgb24".into());
    let mut arguments: Vec<&std::ffi::OsStr> =
        vec!["-v".as_ref(), "error".as_ref(), "-noautorotate".as_ref()];
    if seek {
        arguments.extend([std::ffi::OsStr::new("-ss"), std::ffi::OsStr::new("1")]);
    }
    arguments.extend([
        "-i".as_ref(),
        input.arg(),
        "-vf".as_ref(),
        filter.as_ref(),
        "-frames:v".as_ref(),
        "1".as_ref(),
        "-c:v".as_ref(),
        "png".as_ref(),
        "-f".as_ref(),
        "image2pipe".as_ref(),
        "-".as_ref(),
    ]);
    bounded_tagging_image(run("ffmpeg", &arguments, &input).await?)
}

pub(super) fn bounded_tagging_image(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > crate::wd14_model::MAX_IMAGE_BYTES {
        return Err(Error::Storage(
            "Cannot prepare this file for automatic tagging. Existing tags were kept.".into(),
        ));
    }
    Ok(bytes)
}

/// A small picture of the file for image search. A video gives its first frame when `first`, which
/// sites use for the post's preview, and otherwise a random interior frame.
pub(crate) async fn source_image(
    path: &Path,
    kind: MediaKind,
    duration_ms: Option<i64>,
    first: bool,
) -> Result<Vec<u8>> {
    let seek = if kind == MediaKind::Video && !first {
        // Later searches try different interior frames; a preview the provider has not indexed
        // may still match one.
        let fraction = 0.1 + 0.8 * f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 255.0;
        duration_ms
            .filter(|duration| *duration > 0)
            .map(|duration| duration as f64 / 1000.0 * fraction)
    } else {
        None
    };
    if let Some(decoder) = crate::decoder::get() {
        let path = path.to_owned();
        let bytes = crate::decoder::call(decoder, move |decoder| {
            crate::decoder::png(decoder, &path, kind, seek, 512)
        })
        .await?;
        return bounded_source_image(bytes);
    }
    let input = Input::open(path).await?;
    let filter = with_orientation(
        kind,
        path,
        "scale=512:512:force_original_aspect_ratio=decrease,format=rgb24".into(),
    );
    let seek = seek.map(|seconds| seconds.to_string());
    let mut arguments: Vec<&std::ffi::OsStr> =
        vec!["-v".as_ref(), "error".as_ref(), "-noautorotate".as_ref()];
    if let Some(seek) = &seek {
        arguments.push("-ss".as_ref());
        arguments.push(seek.as_ref());
    }
    arguments.extend([
        "-i".as_ref(),
        input.arg(),
        "-vf".as_ref(),
        filter.as_ref(),
        "-frames:v".as_ref(),
        "1".as_ref(),
        "-c:v".as_ref(),
        "png".as_ref(),
        "-f".as_ref(),
        "image2pipe".as_ref(),
        "-".as_ref(),
    ]);
    bounded_source_image(run("ffmpeg", &arguments, &input).await?)
}

pub(super) fn bounded_source_image(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
        return Err(Error::Storage(
            "Cannot prepare this file for image search. Try another file.".into(),
        ));
    }
    Ok(bytes)
}

/// `size`×`size` grayscale pixels of the displayed picture, or of the video frame at `seek` seconds.
pub(crate) async fn signature_frame(
    path: &Path,
    kind: MediaKind,
    size: u32,
    seek: Option<f64>,
) -> Result<Vec<u8>> {
    if let Some(decoder) = crate::decoder::get() {
        let path = path.to_owned();
        return crate::decoder::call(decoder, move |decoder| {
            crate::decoder::gray(decoder, &path, kind, seek, size)
        })
        .await;
    }
    let input = Input::open(path).await?;
    let filter = with_orientation(
        kind,
        path,
        format!("scale={size}:{size}:flags=area,format=gray"),
    );
    let seek = seek.map(|seconds| format!("{seconds:.2}"));
    let mut arguments: Vec<&std::ffi::OsStr> =
        vec!["-v".as_ref(), "error".as_ref(), "-noautorotate".as_ref()];
    if let Some(seek) = &seek {
        arguments.extend([std::ffi::OsStr::new("-ss"), std::ffi::OsStr::new(seek)]);
    }
    arguments.extend([
        "-i".as_ref(),
        input.arg(),
        "-vf".as_ref(),
        filter.as_ref(),
        "-frames:v".as_ref(),
        "1".as_ref(),
        "-f".as_ref(),
        "rawvideo".as_ref(),
        "-".as_ref(),
    ]);
    let pixels = run("ffmpeg", &arguments, &input).await?;
    if pixels.len() != (size * size) as usize {
        return Err(Error::Storage(format!(
            "unexpected signature sample of {} bytes",
            pixels.len()
        )));
    }
    Ok(pixels)
}

/// 64-bit average hash of the displayed picture, as 16 hex digits.
pub async fn average_hash(path: &Path) -> Result<String> {
    if let Some(decoder) = crate::decoder::get() {
        let path = path.to_owned();
        let pixels = crate::decoder::call(decoder, move |decoder| {
            crate::decoder::gray(decoder, &path, MediaKind::Image, None, 8)
        })
        .await?;
        return Ok(hash_from_pixels(&pixels));
    }
    let input = Input::open(path).await?;
    let filter = with_orientation(
        MediaKind::Image,
        path,
        "scale=8:8:flags=area,format=gray".into(),
    );
    let pixels = run(
        "ffmpeg",
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-noautorotate".as_ref(),
            "-i".as_ref(),
            input.arg(),
            "-vf".as_ref(),
            filter.as_ref(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-f".as_ref(),
            "rawvideo".as_ref(),
            "-".as_ref(),
        ],
        &input,
    )
    .await?;
    if pixels.len() != 64 {
        return Err(Error::Storage(format!(
            "unexpected hash sample of {} bytes",
            pixels.len()
        )));
    }
    Ok(hash_from_pixels(&pixels))
}

pub(super) fn hash_from_pixels(pixels: &[u8]) -> String {
    let mean = pixels.iter().map(|value| f64::from(*value)).sum::<f64>() / pixels.len() as f64;
    pixels
        .chunks(4)
        .map(|nibble| {
            let value = nibble.iter().fold(0u8, |acc, pixel| {
                (acc << 1) | u8::from(f64::from(*pixel) > mean)
            });
            format!("{value:x}")
        })
        .collect()
}
