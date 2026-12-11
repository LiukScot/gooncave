use super::*;

#[test]
fn hash_sets_a_bit_for_each_pixel_brighter_than_the_mean() {
    let mut pixels = [0u8; 64];
    pixels[..4].copy_from_slice(&[255, 0, 255, 255]);
    pixels[60..].copy_from_slice(&[255; 4]);
    assert_eq!(hash_from_pixels(&pixels), "b00000000000000f");
}

#[tokio::test]
async fn a_video_with_a_dark_intro_gets_a_thumbnail_from_its_middle() {
    let directory = tempfile::TempDir::new().unwrap();
    let path = directory.path().join("intro.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x32:d=1.5",
        ])
        .args(["-f", "lavfi", "-i", "color=c=blue:s=64x32:d=2.5"])
        .args([
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0",
            "-c:v",
            "mpeg4",
        ])
        .arg(&path)
        .status()
        .expect("FFmpeg must be installed to run the media tests");
    assert!(status.success());
    let probe = probe(&path, MediaKind::Video).await.unwrap();
    let thumb = thumbnail(
        &path,
        MediaKind::Video,
        probe,
        directory.path(),
        "intro",
        true,
    )
    .await
    .unwrap();
    let frame = image::open(thumb).unwrap().to_rgb8();
    let [red, green, blue] = frame.get_pixel(frame.width() / 2, frame.height() / 2).0;
    assert!(
        blue > 150 && red < 80 && green < 80,
        "got {red},{green},{blue}"
    );
}

#[tokio::test]
async fn a_flat_middle_frame_gives_way_to_one_with_a_picture() {
    let directory = tempfile::TempDir::new().unwrap();
    let path = directory.path().join("fade.mp4");
    // A picture for 1.5 s, then 2.5 s of one colour with a small logo, as in a fade to a card.
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=128x96:d=1.5"])
        .args(["-f", "lavfi", "-i", "color=c=0x1b2730:s=128x96:d=2.5"])
        .args([
            "-filter_complex",
            "[1:v]drawbox=x=4:y=4:w=6:h=5:color=white:t=fill[card];[0:v][card]concat=n=2:v=1:a=0",
            "-c:v",
            "mpeg4",
        ])
        .arg(&path)
        .status()
        .expect("FFmpeg must be installed to run the media tests");
    assert!(status.success());
    let probe = probe(&path, MediaKind::Video).await.unwrap();
    let middle = thumbnail_seek(MediaKind::Video, probe.duration_ms).unwrap();
    let seek = thumbnail_frame(&path, MediaKind::Video, probe.duration_ms)
        .await
        .unwrap();
    assert!(seek < 1.5, "the middle ({middle}) is flat, got {seek}");
    let thumb = thumbnail(
        &path,
        MediaKind::Video,
        probe,
        directory.path(),
        "fade",
        true,
    )
    .await
    .unwrap();
    assert!(thumb.to_string_lossy().ends_with(PICKED_THUMB_SUFFIX));
}

#[test]
fn one_colour_with_a_corner_logo_is_flat_and_a_dark_scene_is_not() {
    let mut card = vec![40u8; 256];
    card[0] = 255;
    assert!(flat(&card));
    let mut scene = vec![10u8; 256];
    scene[100..140].fill(200);
    assert!(!flat(&scene));
}

#[tokio::test]
async fn animated_webp_is_read_from_its_first_frame() {
    let directory = tempfile::TempDir::new().unwrap();
    let path = directory.path().join("loop.webp");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=120x80:rate=5:duration=1",
            "-vf",
            "drawbox=c=blue:t=fill:enable='gte(n,1)'",
        ])
        .args(["-c:v", "libwebp_anim", "-lossless", "1", "-loop", "0"])
        .arg(&path)
        .status()
        .expect("FFmpeg must be installed to run the media tests");
    assert!(status.success());
    assert!(is_animated_webp(&path));
    let misnamed = directory.path().join("loop.png");
    std::fs::copy(&path, &misnamed).unwrap();
    assert!(is_animated_webp(&misnamed));

    let probe = probe(&path, MediaKind::Image).await.unwrap();
    assert_eq!((probe.width, probe.height), (Some(120), Some(80)));
    let thumb = thumbnail(
        &path,
        MediaKind::Image,
        probe,
        directory.path(),
        "loop",
        true,
    )
    .await
    .unwrap();
    assert!(std::fs::read(thumb).unwrap().starts_with(&[0xff, 0xd8]));
    assert_eq!(average_hash(&path).await.unwrap().len(), 16);
    let png = tagging_image(&path, MediaKind::Image, None).await.unwrap();
    let frame = image::load_from_memory(&png).unwrap().to_rgb8();
    let [red, green, blue] = frame.get_pixel(60, 40).0;
    assert!(
        red > 200 && green < 50 && blue < 50,
        "first frame is red, got {red},{green},{blue}"
    );
}

#[tokio::test]
async fn a_video_shorter_than_the_seek_is_tagged_from_its_start() {
    let directory = tempfile::TempDir::new().unwrap();
    let path = directory.path().join("blink.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=10",
            "-t",
            "0.5",
        ])
        .args(["-c:v", "mpeg4"])
        .arg(&path)
        .status()
        .expect("FFmpeg must be installed to run the media tests");
    assert!(status.success());

    let png = tagging_image(&path, MediaKind::Video, Some(500))
        .await
        .unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn kinds_follow_the_reference_extensions() {
    assert_eq!(detect_kind(Path::new("a/B.JPG")), Some(MediaKind::Image));
    assert_eq!(detect_kind(Path::new("clip.webm")), Some(MediaKind::Video));
    assert_eq!(detect_kind(Path::new("photo.dng")), None);
    assert!(is_strip(Some(100), Some(1200)));
    assert!(!is_strip(Some(500), Some(1000)));
    assert!(!is_strip(None, Some(1000)));
}

/// Runs ffmpeg with `arguments`, writing `path`.
fn ffmpeg(arguments: &[&str], path: &Path) {
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error"])
        .args(arguments)
        .arg("-y")
        .arg(path)
        .status()
        .expect("FFmpeg must be installed to run the media tests");
    assert!(status.success());
}

#[tokio::test]
async fn a_gif_has_a_length_and_frames_by_time_and_a_video_says_whether_it_has_sound() {
    let directory = tempfile::TempDir::new().unwrap();
    let gif = directory.path().join("two.gif");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=32x32:r=10:d=1,format=rgb24[a];color=c=white:s=32x32:r=10:d=1,format=rgb24[b];[a][b]concat=n=2:v=1:a=0",
        ],
        &gif,
    );
    let gif_probe = probe(&gif, MediaKind::Image).await.unwrap();
    assert!(
        gif_probe
            .duration_ms
            .is_some_and(|ms| (2000..=2300).contains(&ms)),
        "{gif_probe:?}"
    );
    assert!(!gif_probe.audio);
    let early = signature_frame(&gif, MediaKind::Image, 4, Some(0.5))
        .await
        .unwrap();
    let late = signature_frame(&gif, MediaKind::Image, 4, Some(1.5))
        .await
        .unwrap();
    assert!(early.iter().all(|&v| v < 16) && late.iter().all(|&v| v > 240));

    let still = directory.path().join("still.png");
    ffmpeg(
        &["-f", "lavfi", "-i", "color=c=red:s=8x8", "-frames:v", "1"],
        &still,
    );
    assert_eq!(
        probe(&still, MediaKind::Image).await.unwrap().duration_ms,
        None,
        "a picture has no length"
    );

    let silent = directory.path().join("silent.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=32x32:d=1",
            "-c:v",
            "mpeg4",
        ],
        &silent,
    );
    assert!(!probe(&silent, MediaKind::Video).await.unwrap().audio);
    let loud = directory.path().join("loud.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=32x32:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=d=1",
            "-c:v",
            "mpeg4",
            "-shortest",
        ],
        &loud,
    );
    assert!(probe(&loud, MediaKind::Video).await.unwrap().audio);
    let samples = sound(&loud, 0.25, 0.5).await.unwrap();
    assert!(
        (3900..=4100).contains(&samples.len()),
        "half a second at 8 kHz, one channel: {}",
        samples.len()
    );
    assert!(
        samples.iter().any(|s| s.unsigned_abs() > 1000),
        "the tone is heard"
    );
}

#[test]
fn loudness_is_per_block_in_decibels_down_to_silence() {
    let block = SOUND_RATE as usize / 20;
    let mut samples = vec![0i16; block];
    samples.extend(std::iter::repeat_n(i16::MAX, block));
    samples.extend(std::iter::repeat_n(3, block / 2));
    let curve = loudness(&samples);
    assert_eq!(curve.len(), 2, "a part block is left out");
    assert_eq!(curve[0], -60.0);
    assert!(curve[1].abs() < 0.01, "full scale is 0 dB: {}", curve[1]);
}

#[test]
fn one_sound_matches_itself_a_little_late_but_not_another() {
    let curve: Vec<f64> = (0..40)
        .map(|i| -30.0 + 20.0 * (f64::from(i) / 3.0).sin())
        .collect();
    let late: Vec<f64> = std::iter::once(-30.0)
        .chain(curve.iter().copied())
        .collect();
    assert!(same_sound(&curve, &curve));
    assert!(
        same_sound(&curve, &late),
        "an encoder's padding moves it by a block"
    );
    let other: Vec<f64> = (0..40)
        .map(|i| -30.0 + 20.0 * (f64::from(i) / 2.0).cos())
        .collect();
    assert!(!same_sound(&curve, &other));
    assert!(!same_sound(&curve, &[]), "no sound is not this sound");
    assert!(
        !same_sound(&curve, &curve[..20]),
        "a track that stops halfway is not this one"
    );
}

#[test]
fn sound_windows_stay_inside_the_clip() {
    assert_eq!(sound_window(5.0, 20.0), (4.0, 2.0));
    assert_eq!(sound_window(0.3, 20.0), (0.0, 2.0));
    assert_eq!(sound_window(19.9, 20.0), (18.0, 2.0));
    assert_eq!(
        sound_window(0.5, 1.2),
        (0.0, 1.2),
        "a short clip is compared whole"
    );
}
