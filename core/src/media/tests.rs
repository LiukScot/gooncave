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
