//! The iPhone's own decoders for the core, which cannot start FFmpeg there: ImageIO for
//! pictures and AVFoundation for videos.
use std::{path::Path, ptr::NonNull};

use gooncave_core::{
    decoder::Decoder,
    media::{MediaKind, Probe},
};
use image::RgbImage;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_av_foundation::{
    AVAsset, AVAssetImageGenerator, AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput,
    AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize, CFURL,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGSizeApplyAffineTransform,
};
use objc2_core_media::{CMTime, CMTimeRange};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_image_io::{
    kCGImagePropertyGIFDelayTime, kCGImagePropertyGIFDictionary,
    kCGImagePropertyGIFUnclampedDelayTime, kCGImagePropertyOrientation,
    kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize, CGImageSource,
};

const NO_PICTURE: &str = "no picture in media file";
/// A GIF frame shorter than this plays for [`GIF_DEFAULT_DELAY`], as FFmpeg reads it on desktop.
const GIF_MIN_DELAY: f64 = 0.02;
const GIF_DEFAULT_DELAY: f64 = 0.1;
/// `kAudioFormatLinearPCM`, the four letters `lpcm`.
const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");

pub struct Native;

impl Decoder for Native {
    fn motion(&self, path: &Path, target: &Path, crop: bool) -> Result<(), String> {
        objc2::rc::autoreleasepool(|_| super::motion::encode(path, target, crop))
    }

    fn probe(&self, path: &Path, kind: MediaKind) -> Result<Probe, String> {
        match kind {
            MediaKind::Image => image_probe(path),
            MediaKind::Video => video_probe(path),
        }
    }

    fn frame(
        &self,
        path: &Path,
        kind: MediaKind,
        seek: Option<f64>,
        max: u32,
    ) -> Result<RgbImage, String> {
        match kind {
            MediaKind::Image => pixels(&*image_frame(path, seek, max)?),
            MediaKind::Video => video_frame(path, seek, max),
        }
    }

    fn sound(&self, path: &Path, start: f64, seconds: f64, rate: u32) -> Result<Vec<i16>, String> {
        objc2::rc::autoreleasepool(|_| sound(path, start, seconds, rate))
    }
}

fn image_source(path: &Path) -> Result<CFRetained<CGImageSource>, String> {
    let url = CFURL::from_file_path(path).ok_or("invalid file path")?;
    // SAFETY: no options are passed.
    unsafe { CGImageSource::with_url(&url, None) }.ok_or_else(|| "cannot open the picture".into())
}

fn image_probe(path: &Path) -> Result<Probe, String> {
    let source = image_source(path)?;
    // SAFETY: no options are passed.
    let properties = unsafe { source.properties_at_index(0, None) }.ok_or(NO_PICTURE)?;
    // SAFETY: ImageIO property dictionaries are keyed by CFString.
    let properties: CFRetained<CFDictionary<CFString, CFType>> =
        unsafe { CFRetained::cast_unchecked(properties) };
    let number = |key: &CFString| {
        properties
            .get(key)
            .and_then(|value| value.downcast::<CFNumber>().ok())
            .and_then(|number| number.as_i64())
            .filter(|value| *value > 0)
    };
    // SAFETY: the keys are constants exported by ImageIO.
    let (mut width, mut height, orientation) = unsafe {
        (
            number(kCGImagePropertyPixelWidth),
            number(kCGImagePropertyPixelHeight),
            number(kCGImagePropertyOrientation),
        )
    };
    if width.is_none() || height.is_none() {
        return Err(NO_PICTURE.into());
    }
    // EXIF orientations 5 through 8 turn the picture a quarter.
    if orientation.is_some_and(|orientation| orientation >= 5) {
        std::mem::swap(&mut width, &mut height);
    }
    let duration_ms =
        gif_delays(&source).map(|delays| (delays.iter().sum::<f64>() * 1000.0).round() as i64);
    Ok(Probe {
        width,
        height,
        duration_ms,
        audio: false,
    })
}

/// How long each frame of an animated GIF plays, in seconds; `None` for any other picture.
fn gif_delays(source: &CGImageSource) -> Option<Vec<f64>> {
    // SAFETY: plain read of an opened source.
    let count = unsafe { source.count() };
    if count < 2 {
        return None;
    }
    let gif = |index: usize| {
        // SAFETY: `index` is below the source's count; no options are passed.
        let properties = unsafe { source.properties_at_index(index, None) }?;
        // SAFETY: ImageIO property dictionaries are keyed by CFString.
        let properties: CFRetained<CFDictionary<CFString, CFType>> =
            unsafe { CFRetained::cast_unchecked(properties) };
        // SAFETY: the keys are constants exported by ImageIO.
        let gif = properties
            .get(unsafe { kCGImagePropertyGIFDictionary })?
            .downcast::<CFDictionary>()
            .ok()?;
        // SAFETY: the GIF dictionary is keyed by CFString too.
        let gif: CFRetained<CFDictionary<CFString, CFType>> =
            unsafe { CFRetained::cast_unchecked(gif) };
        Some(gif)
    };
    // Another picture of several frames, such as an animated PNG, is no GIF.
    gif(0)?;
    let delay = |index: usize| {
        let gif = gif(index)?;
        let read = |key: &CFString| {
            gif.get(key)
                .and_then(|value| value.downcast::<CFNumber>().ok())
                .and_then(|number| number.as_f64())
        };
        // SAFETY: the keys are constants exported by ImageIO.
        unsafe {
            read(kCGImagePropertyGIFUnclampedDelayTime)
                .or_else(|| read(kCGImagePropertyGIFDelayTime))
        }
    };
    // A frame that gives no delay plays for the default one, so the frames after it keep their
    // place in time.
    Some(
        (0..count)
            .map(|index| {
                delay(index)
                    .filter(|delay| *delay >= GIF_MIN_DELAY)
                    .unwrap_or(GIF_DEFAULT_DELAY)
            })
            .collect(),
    )
}

/// The frame of an animated GIF that plays at `seek` seconds; the first for any other picture.
fn frame_at(source: &CGImageSource, seek: Option<f64>) -> usize {
    let (Some(seek), Some(delays)) = (seek, gif_delays(source)) else {
        return 0;
    };
    let mut end = 0.0;
    for (index, delay) in delays.iter().enumerate() {
        end += delay;
        if seek < end {
            return index;
        }
    }
    delays.len() - 1
}

fn image_frame(path: &Path, seek: Option<f64>, max: u32) -> Result<CFRetained<CGImage>, String> {
    let source = image_source(path)?;
    let index = frame_at(&source, seek);
    let yes = CFBoolean::new(true);
    let max = CFNumber::new_i64(max.into());
    // SAFETY: the keys are constants exported by ImageIO.
    let keys: [&CFString; 3] = unsafe {
        [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
        ]
    };
    let values: [&CFType; 3] = [yes.as_ref(), yes.as_ref(), max.as_ref()];
    let options = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    // SAFETY: the options hold the value types ImageIO documents for these keys.
    unsafe { source.thumbnail_at_index(index, Some(options.as_ref())) }
        .ok_or_else(|| "cannot decode the picture".into())
}

fn asset(path: &Path) -> Result<Retained<AVAsset>, String> {
    let path = path.to_str().ok_or("invalid file path")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    // SAFETY: `url` is a file URL.
    Ok(unsafe { AVAsset::assetWithURL(&url) })
}

fn video_probe(path: &Path) -> Result<Probe, String> {
    let asset = asset(path)?;
    // SAFETY: AVMediaTypeVideo is a constant exported by AVFoundation.
    let video = unsafe { AVMediaTypeVideo }.ok_or("AVFoundation is unavailable")?;
    // The synchronous accessors block until the file's header is read, which is
    // what this background call wants.
    #[allow(deprecated)]
    let track = unsafe { asset.tracksWithMediaType(video) }
        .firstObject()
        .ok_or(NO_PICTURE)?;
    // SAFETY: plain property reads on a loaded track.
    let size =
        unsafe { CGSizeApplyAffineTransform(track.naturalSize(), track.preferredTransform()) };
    let (width, height) = (
        size.width.abs().round() as i64,
        size.height.abs().round() as i64,
    );
    if width <= 0 || height <= 0 {
        return Err(NO_PICTURE.into());
    }
    // SAFETY: plain property read.
    let seconds = unsafe { asset.duration().seconds() };
    Ok(Probe {
        width: Some(width),
        height: Some(height),
        duration_ms: (seconds.is_finite() && seconds > 0.0)
            .then(|| (seconds * 1000.0).round() as i64),
        audio: audio_track(&asset)?.is_some(),
    })
}

fn audio_track(
    asset: &AVAsset,
) -> Result<Option<Retained<objc2_av_foundation::AVAssetTrack>>, String> {
    // SAFETY: AVMediaTypeAudio is a constant exported by AVFoundation.
    let audio = unsafe { AVMediaTypeAudio }.ok_or("AVFoundation is unavailable")?;
    // Blocks until the header is read, which this background call wants.
    #[allow(deprecated)]
    // SAFETY: plain read of the asset's tracks.
    Ok(unsafe { asset.tracksWithMediaType(audio) }.firstObject())
}

/// The sound from `start` for `seconds`, mixed to one channel of 16-bit samples at `rate`.
fn sound(path: &Path, start: f64, seconds: f64, rate: u32) -> Result<Vec<i16>, String> {
    let asset = asset(path)?;
    let track = audio_track(&asset)?.ok_or("no sound in media file")?;
    let describe =
        |error: Retained<objc2_foundation::NSError>| error.localizedDescription().to_string();
    // SAFETY: the reader reads `asset`, which outlives it here, on this blocking thread.
    let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(&asset) }.map_err(describe)?;
    let keys = [
        "AVFormatIDKey",
        "AVSampleRateKey",
        "AVNumberOfChannelsKey",
        "AVLinearPCMBitDepthKey",
        "AVLinearPCMIsFloatKey",
        "AVLinearPCMIsBigEndianKey",
        "AVLinearPCMIsNonInterleaved",
    ]
    .map(NSString::from_str);
    let values = [
        NSNumber::numberWithUnsignedInt(LINEAR_PCM),
        NSNumber::numberWithDouble(f64::from(rate)),
        NSNumber::numberWithUnsignedInt(1),
        NSNumber::numberWithUnsignedInt(16),
        NSNumber::numberWithBool(false),
        NSNumber::numberWithBool(false),
        NSNumber::numberWithBool(false),
    ];
    let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
    let values: Vec<&AnyObject> = values.iter().map(|value| value.as_ref()).collect();
    let settings = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
    let mut bytes = Vec::new();
    // SAFETY: the settings are the linear PCM keys AVFoundation documents; each buffer is copied
    // into `bytes` before the next is asked for.
    unsafe {
        let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
            &track,
            Some(&settings),
        );
        reader.setTimeRange(CMTimeRange {
            start: CMTime::with_seconds(start, 600),
            duration: CMTime::with_seconds(seconds, 600),
        });
        if !reader.canAddOutput(&output) {
            return Err("cannot read the sound".into());
        }
        reader.addOutput(&output);
        if !reader.startReading() {
            return Err(reader
                .error()
                .map_or("cannot read the sound".into(), describe));
        }
        while let Some(buffer) = output.copyNextSampleBuffer() {
            let Some(block) = buffer.data_buffer() else {
                continue;
            };
            let length = block.data_length();
            if length == 0 {
                continue;
            }
            let at = bytes.len();
            bytes.resize(at + length, 0u8);
            let destination =
                NonNull::new(bytes[at..].as_mut_ptr().cast()).ok_or("empty buffer")?;
            if block.copy_data_bytes(0, length, destination) != 0 {
                return Err("cannot copy the sound".into());
            }
        }
        if reader.status() == AVAssetReaderStatus::Failed {
            return Err(reader
                .error()
                .map_or("cannot read the sound".into(), describe));
        }
    }
    Ok(bytes
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect())
}

fn video_frame(path: &Path, seek: Option<f64>, max: u32) -> Result<RgbImage, String> {
    let asset = asset(path)?;
    // SAFETY: the generator reads `asset`, which outlives it here.
    let generator = unsafe { AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset) };
    let time = unsafe {
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(f64::from(max), f64::from(max)));
        CMTime::with_seconds(seek.unwrap_or(0.0), 600)
    };
    // This runs on a blocking worker thread, where the synchronous call is fine.
    #[allow(deprecated)]
    // SAFETY: a null `actualTime` is allowed.
    let frame = unsafe { generator.copyCGImageAtTime_actualTime_error(time, std::ptr::null_mut()) };
    let frame = frame.map_err(|error| error.localizedDescription().to_string())?;
    pixels(&frame)
}

/// Draws the picture into an 8-bit RGB buffer, top row first.
fn pixels(picture: &CGImage) -> Result<RgbImage, String> {
    let (width, height) = (
        CGImage::width(Some(picture)),
        CGImage::height(Some(picture)),
    );
    if width == 0 || height == 0 {
        return Err(NO_PICTURE.into());
    }
    let mut rgbx = vec![0u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb().ok_or("cannot create a color space")?;
    // SAFETY: `rgbx` holds `height` rows of `width * 4` bytes and outlives the context.
    let context = unsafe {
        CGBitmapContextCreate(
            rgbx.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::NoneSkipLast.0,
        )
    }
    .ok_or("cannot create a drawing buffer")?;
    let area = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&context), area, Some(picture));
    drop(context);
    let rgb = rgbx
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    RgbImage::from_raw(width as u32, height as u32, rgb).ok_or_else(|| NO_PICTURE.into())
}
