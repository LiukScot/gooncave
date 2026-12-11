//! Probing media with ffprobe and ffmpeg: size, duration, orientation and content checks.

use super::*;

/// Whether the bytes are an animated WebP, whatever the extension; FFmpeg's WebP decoder
/// cannot read those.
pub(super) fn is_animated_webp(path: &Path) -> bool {
    let mut header = [0u8; 21];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_ok()
        && &header[..4] == b"RIFF"
        && &header[8..16] == b"WEBPVP8X"
        && header[20] & 0x02 != 0
}

pub(super) fn first_frame_png(path: &Path) -> Result<Vec<u8>> {
    let unreadable = |error: image::ImageError| {
        Error::Storage(format!("cannot read the animated WebP: {error}"))
    };
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    // A forged canvas size must not exhaust memory.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().map_err(unreadable)?;
    let mut png = Vec::new();
    picture
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(unreadable)?;
    Ok(png)
}

/// What FFmpeg reads for a file: the file itself, or the first frame of an animated WebP
/// decoded here and piped in as PNG.
pub(super) struct Input<'a> {
    pub(super) path: &'a Path,
    pub(super) frame: Option<Vec<u8>>,
}

impl<'a> Input<'a> {
    pub(super) async fn open(path: &'a Path) -> Result<Self> {
        let frame = if is_animated_webp(path) {
            let owned = path.to_owned();
            let decode = tokio::task::spawn_blocking(move || first_frame_png(&owned));
            Some(
                tokio::time::timeout(TOOL_TIMEOUT, decode)
                    .await
                    .map_err(|_| Error::Storage("WebP decoder timed out".into()))?
                    .map_err(|error| Error::Storage(format!("WebP decoder stopped: {error}")))??,
            )
        } else {
            None
        };
        Ok(Self { path, frame })
    }

    pub(super) fn arg(&self) -> &std::ffi::OsStr {
        match self.frame {
            Some(_) => "pipe:0".as_ref(),
            None => self.path.as_os_str(),
        }
    }
}

pub(super) async fn run(
    program: &str,
    arguments: &[&std::ffi::OsStr],
    input: &Input<'_>,
) -> Result<Vec<u8>> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(if input.frame.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            Error::Storage(format!(
                "cannot start {program}: {error}. Install FFmpeg to read media files."
            ))
        })?;
    let stdin = child.stdin.take();
    let feed = async {
        if let (Some(mut stdin), Some(frame)) = (stdin, &input.frame) {
            stdin.write_all(frame).await?;
        }
        Ok::<_, std::io::Error>(())
    };
    let (fed, output) = tokio::time::timeout(TOOL_TIMEOUT, async {
        tokio::join!(feed, child.wait_with_output())
    })
    .await
    .map_err(|_| Error::Storage(format!("{program} timed out")))?;
    let output = output?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Storage(format!(
            "{program} failed: {}",
            message.lines().last().unwrap_or("no output")
        )));
    }
    // A tool that exits successfully may close stdin before reading the whole frame.
    match fed {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => Err(error.into()),
        _ => Ok(output.stdout),
    }
}

/// EXIF orientation (1 through 8); 1 when the file has none or it cannot be read.
pub(super) fn orientation(path: &Path) -> u32 {
    let Ok(file) = std::fs::File::open(path) else {
        return 1;
    };
    exif::Reader::new()
        .read_from_container(&mut std::io::BufReader::new(file))
        .ok()
        .and_then(|exif| {
            exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
                .and_then(|field| field.value.get_uint(0))
        })
        .filter(|value| (1..=8).contains(value))
        .unwrap_or(1)
}

// Applied by hand with -noautorotate so every FFmpeg version rotates photos the same way.
pub(super) fn orientation_filter(orientation: u32) -> Option<&'static str> {
    match orientation {
        2 => Some("hflip"),
        3 => Some("hflip,vflip"),
        4 => Some("vflip"),
        5 => Some("transpose=0"),
        6 => Some("transpose=1"),
        7 => Some("transpose=3"),
        8 => Some("transpose=2"),
        _ => None,
    }
}

pub(super) fn with_orientation(kind: MediaKind, path: &Path, filter: String) -> String {
    match (kind, orientation_filter(orientation(path))) {
        (MediaKind::Image, Some(rotate)) => format!("{rotate},{filter}"),
        _ => filter,
    }
}

/// Width and height as displayed (after EXIF rotation) and the duration of videos.
pub async fn probe(path: &Path, kind: MediaKind) -> Result<Probe> {
    if let Some(decoder) = crate::decoder::get() {
        let path = path.to_owned();
        return crate::decoder::call(decoder, move |decoder| decoder.probe(&path, kind)).await;
    }
    let input = Input::open(path).await?;
    let output = run(
        "ffprobe",
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-print_format".as_ref(),
            "json".as_ref(),
            "-show_streams".as_ref(),
            "-show_format".as_ref(),
            input.arg(),
        ],
        &input,
    )
    .await?;
    let report: Value = serde_json::from_slice(&output)
        .map_err(|error| Error::Storage(format!("invalid ffprobe report: {error}")))?;
    let stream = report["streams"].as_array().and_then(|streams| {
        streams.iter().find(|stream| {
            stream["codec_type"] == "video"
                && stream["width"].as_i64().is_some_and(|width| width > 0)
                && stream["height"].as_i64().is_some_and(|height| height > 0)
        })
    });
    let Some(stream) = stream else {
        return Err(Error::Storage("no picture in media file".into()));
    };
    let (mut width, mut height) = (stream["width"].as_i64(), stream["height"].as_i64());
    if kind == MediaKind::Image && orientation(path) >= 5 {
        std::mem::swap(&mut width, &mut height);
    }
    // The picture's own length: a longer sound track lengthens the file's, so two copies of one
    // clip that differ only in their sound would take their frames at different moments. A GIF's
    // is the sum of its frame delays.
    let duration_ms = (kind == MediaKind::Video || is_gif(path) || stream["codec_name"] == "gif")
        .then(|| {
            [&stream["duration"], &report["format"]["duration"]]
                .into_iter()
                .find_map(|duration| duration.as_str()?.parse::<f64>().ok())
                // A GIF of one frame may say 0; a video keeps whatever it says, as it always has.
                .filter(|seconds| *seconds > 0.0 || kind == MediaKind::Video)
                .map(|seconds| (seconds * 1000.0).round() as i64)
        })
        .flatten();
    let audio = report["streams"]
        .as_array()
        .is_some_and(|streams| streams.iter().any(|stream| stream["codec_type"] == "audio"));
    Ok(Probe {
        width,
        height,
        duration_ms,
        audio,
    })
}

/// Whether the bytes are a picture or video FFmpeg can decode as `kind`.
pub async fn content_matches(path: &Path, kind: MediaKind) -> bool {
    let sniffed =
        infer::get_from_path(path)
            .ok()
            .flatten()
            .and_then(|kind| match kind.matcher_type() {
                infer::MatcherType::Image => Some(MediaKind::Image),
                infer::MatcherType::Video => Some(MediaKind::Video),
                _ => None,
            });
    match sniffed {
        Some(sniffed) => sniffed == kind,
        // Some containers (WMV/ASF) have no signature the sniffer knows; the decoder decides.
        None => probe(path, kind).await.is_ok(),
    }
}
