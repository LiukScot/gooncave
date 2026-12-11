//! The sound of a clip, compared by how loud it is over time: two encodings of one sound track
//! rise and fall together, another track does not.

use super::*;

/// Samples per second read for a comparison: enough for the loudness of speech and music.
pub(crate) const SOUND_RATE: u32 = 8000;
/// Seconds of sound compared around each moment.
pub(crate) const SOUND_WINDOW: f64 = 2.0;
/// Samples in one loudness block, 50 ms.
const BLOCK: usize = SOUND_RATE as usize / 20;
/// Blocks quieter than this count as silence: the noise AAC and Opus add stays below it.
const SILENCE_FLOOR_DB: f64 = -60.0;
/// Blocks one copy may lag the other: encoders pad the start of a track by a few milliseconds.
const MAX_SHIFT_BLOCKS: usize = 2;
/// Largest average difference, in decibels, between the loudness of two copies of one sound.
/// Measured on 2 s of speech-like noise and of a beat: AAC at 64 against 192 kbit/s differs by at
/// most 0.4 dB and Opus by 1.3 dB; another sound of the same kind by 3.3 dB or more. Set below the
/// middle, since keeping a re-dubbed file costs less than losing the person's sound.
pub(crate) const MAX_LOUDNESS_DIFFERENCE_DB: f64 = 2.0;

/// The sound of `path` from `start` for `seconds`, mixed to one channel at [`SOUND_RATE`].
pub(crate) async fn sound(path: &Path, start: f64, seconds: f64) -> Result<Vec<i16>> {
    if let Some(decoder) = crate::decoder::get() {
        let path = path.to_owned();
        return crate::decoder::call(decoder, move |decoder| {
            decoder.sound(&path, start, seconds, SOUND_RATE)
        })
        .await;
    }
    let (start, seconds, rate) = (
        format!("{start:.3}"),
        format!("{seconds:.3}"),
        SOUND_RATE.to_string(),
    );
    let input = Input { path, frame: None };
    let bytes = run(
        "ffmpeg",
        &[
            "-v".as_ref(),
            "error".as_ref(),
            "-ss".as_ref(),
            start.as_ref(),
            "-t".as_ref(),
            seconds.as_ref(),
            "-i".as_ref(),
            path.as_os_str(),
            "-vn".as_ref(),
            "-ac".as_ref(),
            "1".as_ref(),
            "-ar".as_ref(),
            rate.as_ref(),
            "-f".as_ref(),
            "s16le".as_ref(),
            "-".as_ref(),
        ],
        &input,
    )
    .await?;
    Ok(bytes
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect())
}

/// The loudness of each 50 ms block in decibels below full scale, no quieter than silence.
pub(crate) fn loudness(samples: &[i16]) -> Vec<f64> {
    samples
        .chunks_exact(BLOCK)
        .map(|block| {
            let power = block
                .iter()
                .map(|sample| (f64::from(*sample) / 32768.0).powi(2))
                .sum::<f64>()
                / BLOCK as f64;
            (10.0 * power.log10()).max(SILENCE_FLOOR_DB)
        })
        .collect()
}

/// Whether two loudness curves are one sound: as long, and on average within
/// [`MAX_LOUDNESS_DIFFERENCE_DB`] once one is shifted by the few blocks that lines them up best.
pub(crate) fn same_sound(a: &[f64], b: &[f64]) -> bool {
    // A track that ends sooner would be compared only where both have sound.
    if a.len().abs_diff(b.len()) > MAX_SHIFT_BLOCKS {
        return false;
    }
    let difference = |a: &[f64], b: &[f64]| {
        let length = a.len().min(b.len());
        (length > 0)
            .then(|| a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f64>() / length as f64)
    };
    let best = (0..=MAX_SHIFT_BLOCKS)
        .flat_map(|shift| {
            [
                difference(a.get(shift..).unwrap_or(&[]), b),
                difference(a, b.get(shift..).unwrap_or(&[])),
            ]
        })
        .flatten()
        .fold(f64::INFINITY, f64::min);
    best <= MAX_LOUDNESS_DIFFERENCE_DB
}

/// Where the window around `moment` starts and how long it is, inside a clip of `seconds`.
pub(crate) fn sound_window(moment: f64, seconds: f64) -> (f64, f64) {
    let length = SOUND_WINDOW.min(seconds);
    let start = (moment - length / 2.0).clamp(0.0, (seconds - length).max(0.0));
    (start, length)
}
