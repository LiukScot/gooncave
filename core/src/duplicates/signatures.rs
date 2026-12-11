//! Picture signatures and the pairs of files worth comparing.

use super::*;

/// One file of a candidate group, read with its folder so the original can be resolved.
#[derive(Clone)]
pub(super) struct Candidate {
    pub(super) id: String,
    pub(super) folder: String,
    pub(super) sha256: String,
    pub(super) kind: MediaKind,
    pub(super) size: i64,
    pub(super) path: String,
    pub(super) duration_ms: Option<i64>,
    pub(super) width: i64,
    pub(super) height: i64,
    pub(super) phash: Option<String>,
    /// The thumbnail stands in for an original that is not on this device.
    pub(super) thumbnail: Option<String>,
    pub(super) summary: Value,
}

impl Candidate {
    /// What a stored signature was made from: a thumbnail's must not pass for the original's once
    /// the original arrives.
    pub(super) fn source_hash(&self) -> String {
        match self.thumbnail {
            Some(_) => format!("thumb:{}", self.sha256),
            None => self.sha256.clone(),
        }
    }
}

pub(super) enum Signature {
    Image(Vec<u8>),
    Video(Vec<Vec<u8>>),
}

impl Signature {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Image(_) => "IMAGE",
            Self::Video(_) => "VIDEO",
        }
    }

    /// The reference layout: image pixels as they are; for a video a little-endian `u32` frame
    /// count, then each frame as a `u32` length and its pixels.
    pub(super) fn encode(&self) -> Vec<u8> {
        match self {
            Self::Image(pixels) => pixels.clone(),
            Self::Video(frames) => {
                let mut data = (frames.len() as u32).to_le_bytes().to_vec();
                for frame in frames {
                    data.extend((frame.len() as u32).to_le_bytes());
                    data.extend(frame);
                }
                data
            }
        }
    }

    pub(super) fn decode(kind: &str, data: &[u8]) -> Option<Self> {
        match kind {
            "IMAGE" => Some(Self::Image(data.to_vec())),
            "VIDEO" => {
                let read = |offset: usize| -> Option<usize> {
                    Some(
                        u32::from_le_bytes(data.get(offset..offset + 4)?.try_into().ok()?) as usize,
                    )
                };
                let count = read(0)?;
                let mut offset = 4;
                let mut frames = Vec::new();
                for _ in 0..count {
                    let length = read(offset)?;
                    offset += 4;
                    frames.push(data.get(offset..offset + length)?.to_vec());
                    offset += length;
                }
                Some(Self::Video(frames))
            }
            _ => None,
        }
    }
}

/// Mean absolute pixel difference from 0 (equal) to 1; buffers of different length never match.
pub(crate) fn difference(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 1.0;
    }
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    sum as f64 / (a.len() as f64 * 255.0)
}

/// Largest absolute difference of any single sample, from 0 (equal) to 1. The mean hides a local
/// edit: a retouch that fills a few samples of a 96x96 grid moves the mean by far less than the
/// noise between two encodings of one picture, and moves its own samples by a lot.
pub(crate) fn largest_difference(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 1.0;
    }
    let peak = a
        .iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0);
    f64::from(peak) / 255.0
}

/// Side of the block that [`largest_block_difference`] averages.
pub(super) const BLOCK: usize = 4;

/// [`largest_difference`] after averaging the signed differences over BLOCK x BLOCK blocks of the
/// square grid. A small preview is blurred and resampled, so single samples of the same picture
/// stray by tens of levels along edges; a retouch fills a whole block and still stands out.
pub(crate) fn largest_block_difference(a: &[u8], b: &[u8]) -> f64 {
    let side = (a.len() as f64).sqrt() as usize;
    if a.len() != b.len() || side * side != a.len() || side < BLOCK {
        return largest_difference(a, b);
    }
    let diff = |x: usize, y: usize| i32::from(a[y * side + x]) - i32::from(b[y * side + x]);
    let mut peak = 0;
    for top in 0..=side - BLOCK {
        for left in 0..=side - BLOCK {
            let sum: i32 = (top..top + BLOCK)
                .flat_map(|y| (left..left + BLOCK).map(move |x| (x, y)))
                .map(|(x, y)| diff(x, y))
                .sum();
            peak = peak.max(sum.unsigned_abs() as usize / (BLOCK * BLOCK));
        }
    }
    peak as f64 / 255.0
}

pub(super) fn largest(a: &Signature, b: &Signature) -> f64 {
    match (a, b) {
        (Signature::Image(a), Signature::Image(b)) => largest_difference(a, b),
        (Signature::Video(a), Signature::Video(b)) if !a.is_empty() && a.len() == b.len() => a
            .iter()
            .zip(b)
            .map(|(x, y)| largest_difference(x, y))
            .fold(0.0, f64::max),
        _ => 1.0,
    }
}

/// Whether two signatures are one picture: close on average and with no sample far off.
pub(super) fn same_picture(a: &Signature, b: &Signature, threshold: f64) -> bool {
    compare(a, b) <= threshold && largest(a, b) <= MAX_SAMPLE_DIFFERENCE
}

/// [`same_picture`] for two sizes of one picture, where scaling blurs every sample a little.
pub(super) fn same_rescaled_picture(a: &Signature, b: &Signature) -> bool {
    match (a, b) {
        (Signature::Image(a), Signature::Image(b)) => gallery_matches::same_picture(a, b),
        (Signature::Video(a), Signature::Video(b)) => same_clip(a, b),
        _ => false,
    }
}

/// Whether the frames of two clips, taken at the same moments, show one clip at any size: as many
/// frames, each one the same picture.
pub(crate) fn same_clip(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    !a.is_empty()
        && a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| gallery_matches::same_picture(x, y))
}

/// Whether two durations, in any one unit, are those of one clip: within
/// [`MAX_DURATION_DIFFERENCE`] of the longer one.
pub(crate) fn close_durations(a: i64, b: i64) -> bool {
    let (shorter, longer) = (a.min(b), a.max(b));
    (longer - shorter) as f64 <= longer as f64 * MAX_DURATION_DIFFERENCE
}

/// The moments, in seconds, at which a clip of `seconds` is sampled: `count` points spread evenly
/// inside it (¼, ½ and ¾ for three), or 1 s in when its length is unknown.
pub(crate) fn clip_moments(seconds: f64, count: u32) -> Vec<f64> {
    let count = count.max(1);
    if seconds > 0.0 {
        (1..=count)
            .map(|i| seconds * f64::from(i) / f64::from(count + 1))
            .collect()
    } else {
        vec![1.0]
    }
}

/// `size`×`size` grayscale samples of a clip at each of `moments`. A moment past the last frame
/// yields nothing; the others still stand for the clip. `kind` is how the file is read: a GIF is
/// an image with frames.
pub(crate) async fn clip_frames(
    path: &Path,
    kind: MediaKind,
    moments: &[f64],
    size: u32,
) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    for moment in moments {
        if let Ok(frame) = media::signature_frame(path, kind, size, Some(*moment)).await {
            frames.push(frame);
        }
    }
    frames
}

/// Sizes of one media type, each with its file count, joined while each shape is within
/// [`gallery_matches::MAX_RATIO_DIFFERENCE`] of the previous one, so copies at other resolutions
/// meet. Only groups with two files or more.
pub(super) fn shape_groups(
    mut sizes: Vec<(String, i64, i64, i64)>,
) -> Vec<(String, Vec<(i64, i64)>)> {
    let ratio = |w: i64, h: i64| w as f64 / h as f64;
    sizes.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(ratio(a.1, a.2).total_cmp(&ratio(b.1, b.2)))
    });
    // Kind, the shapes joined so far, and how many files they hold.
    type Group = (String, Vec<(i64, i64)>, i64);
    let mut groups: Vec<Group> = Vec::new();
    for (kind, width, height, count) in sizes {
        match groups.last_mut() {
            Some((last, members, total))
                if *last == kind
                    && members.last().is_some_and(|(w, h)| {
                        (ratio(width, height) / ratio(*w, *h) - 1.0).abs()
                            <= gallery_matches::MAX_RATIO_DIFFERENCE
                    }) =>
            {
                members.push((width, height));
                *total += count;
            }
            _ => groups.push((kind, vec![(width, height)], count)),
        }
    }
    groups
        .into_iter()
        .filter(|(.., total)| *total >= 2)
        .map(|(kind, members, _)| (kind, members))
        .collect()
}

/// Pairs whose average hashes are close: copies at other sizes, which file size does not bring
/// together. Stops at `max_pairs`: a group of near-identical pictures would otherwise hold every
/// pair of it in memory.
pub(super) fn near_hash_pairs(hashes: &[Option<u64>], max_pairs: usize) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for i in 0..hashes.len() {
        for j in i + 1..hashes.len() {
            if pairs.len() >= max_pairs {
                return pairs;
            }
            if let (Some(a), Some(b)) = (hashes[i], hashes[j]) {
                if (a ^ b).count_ones() <= MAX_NEAR_HASH_DISTANCE {
                    pairs.push((i, j));
                }
            }
        }
    }
    pairs
}

/// Videos of about the same length, closest first: copies of one clip encoded at another bitrate,
/// which file size does not bring together and which have no average hash. Stops at `max_pairs`.
pub(super) fn near_duration_pairs(
    durations: &[Option<i64>],
    max_pairs: usize,
) -> Vec<(usize, usize)> {
    let mut order: Vec<(i64, usize)> = durations
        .iter()
        .enumerate()
        .filter_map(|(i, d)| d.filter(|d| *d > 0).map(|d| (d, i)))
        .collect();
    order.sort_unstable();
    let mut pairs = Vec::new();
    for offset in 1..order.len() {
        let mut any = false;
        for window in order.windows(offset + 1) {
            let ((shorter, a), (longer, b)) = (window[0], window[offset]);
            if !close_durations(shorter, longer) {
                continue;
            }
            any = true;
            if pairs.len() >= max_pairs {
                return pairs;
            }
            pairs.push((a.min(b), a.max(b)));
        }
        if !any {
            break;
        }
    }
    pairs
}

pub(super) fn compare(a: &Signature, b: &Signature) -> f64 {
    match (a, b) {
        (Signature::Image(a), Signature::Image(b)) => difference(a, b),
        // A frame that could not be taken shifts the others: frame 1 of one clip would be
        // compared with frame 2 of the other, and a single frame would stand for a whole clip.
        (Signature::Video(a), Signature::Video(b)) if !a.is_empty() && a.len() == b.len() => {
            a.iter().zip(b).map(|(x, y)| difference(x, y)).sum::<f64>() / a.len() as f64
        }
        _ => 1.0,
    }
}

/// Pairs to compare within one group: neighbours by file size first, then every pair of a small
/// group, stopping at `max_pairs`.
pub(super) fn comparison_pairs(sizes: &[(i64, &str)], max_pairs: u64) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    if sizes.len() < 2 || max_pairs == 0 {
        return pairs;
    }
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|a, b| sizes[*a].cmp(&sizes[*b]));
    let mut seen = HashSet::new();
    let mut push = |a: usize, b: usize, pairs: &mut Vec<(usize, usize)>| {
        let pair = (a.min(b), a.max(b));
        if a != b && seen.insert(pair) {
            pairs.push(pair);
        }
        pairs.len() as u64 >= max_pairs
    };
    for offset in 1..=MAX_SIZE_NEIGHBOR_OFFSETS {
        for i in 0..order.len().saturating_sub(offset) {
            if push(order[i], order[i + offset], &mut pairs) {
                return pairs;
            }
        }
    }
    if sizes.len() > SMALL_GROUP_FULL_COMPARE_LIMIT {
        return pairs;
    }
    for i in 0..sizes.len() {
        for j in i + 1..sizes.len() {
            if push(i, j, &mut pairs) {
                return pairs;
            }
        }
    }
    pairs
}

pub(super) fn find_root(parent: &mut [usize], x: usize) -> usize {
    let mut root = x;
    while parent[root] != root {
        root = parent[root];
    }
    let mut node = x;
    while parent[node] != root {
        node = std::mem::replace(&mut parent[node], root);
    }
    root
}

pub(super) async fn build_signature(
    db: &Database,
    file: &Candidate,
    options: &Options,
) -> Option<Signature> {
    if let Some(thumbnail) = &file.thumbnail {
        // A strip's thumbnail is a crop of its top: it does not stand for the whole picture.
        if thumbnail.ends_with(crate::media::CROPPED_THUMB_SUFFIX) {
            return None;
        }
        let name = Path::new(thumbnail).file_name()?;
        let path = db.library().thumbnails.join(name);
        return media::signature_frame(&path, MediaKind::Image, options.sample_size, None)
            .await
            .ok()
            .map(Signature::Image);
    }
    let path = db
        .library()
        .resolve_file(Path::new(&file.folder), Path::new(&file.path))
        .ok()?;
    let size = options.sample_size;
    match file.kind {
        MediaKind::Image => media::signature_frame(&path, MediaKind::Image, size, None)
            .await
            .ok()
            .map(Signature::Image),
        MediaKind::Video => {
            // Probed again: a duration stored before the probe measured the picture's own length
            // may include a longer sound track.
            let duration_ms = media::probe(&path, MediaKind::Video)
                .await
                .ok()
                .and_then(|probe| probe.duration_ms)
                .or(file.duration_ms);
            let moments = clip_moments(
                duration_ms.unwrap_or(0) as f64 / 1000.0,
                options.video_frames,
            );
            let frames = clip_frames(&path, MediaKind::Video, &moments, size).await;
            (!frames.is_empty()).then_some(Signature::Video(frames))
        }
    }
}

pub(super) fn progress(
    phase: &str,
    processed: usize,
    total: i64,
    comparisons: u64,
    groups: usize,
    skipped: usize,
    message: String,
) -> Value {
    json!({"phase":phase,"processed":processed,"total":total,"comparisons":comparisons,"groups":groups,"skippedNoSignature":skipped,"message":message})
}

/// Changes when a library file is added, removed, trashed, restored, gets its size or changes
/// in place, so a finished scan can tell that it no longer covers the library. Taken before a
/// scan reads the files.
pub(super) fn library_stamp(c: &Connection) -> Result<String> {
    stamp_with(c, uses_thumbnails(c)?)
}

/// [`library_stamp`] for a scan that already read the thumbnail setting.
pub(super) fn stamp_with(c: &Connection, thumbnails: bool) -> Result<String> {
    let stamp: String = c.query_row(
        &format!(
            "SELECT COUNT(*) || ':' || COALESCE(MAX(rowid), 0) || ':' || COALESCE(MAX(f.updated_at), '')
               || ':' || (SELECT COUNT(*) || ':' || COALESCE(MAX(trashed_at), '') FROM trash) FROM files f
             WHERE f.folder_id IN (SELECT id FROM library_folders) AND {}
               AND f.width > 0 AND f.height > 0",
            readable(thumbnails)
        ),
        [],
        |r| r.get(0),
    )?;
    // Turning thumbnails on or off changes which files a scan reads.
    Ok(if thumbnails {
        format!("{stamp}:thumbnails")
    } else {
        stamp
    })
}

pub(super) async fn save_signatures(
    db: &Database,
    sample: u32,
    fresh: Vec<(String, String, &'static str, Vec<u8>)>,
) -> Result<()> {
    db.call(move |c| {
        let transaction = c.transaction()?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO file_signatures (file_id, kind, sample_size, data, source_hash) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(file_id) DO UPDATE SET kind = excluded.kind, sample_size = excluded.sample_size, data = excluded.data,
                   source_hash = excluded.source_hash, created_at = datetime('now')",
            )?;
            for (id, hash, kind, data) in &fresh {
                insert.execute(params![id, kind, sample, data, hash])?;
            }
        }
        transaction.commit()?;
        Ok(())
    })
    .await
}

/// Pairs with close hashes first, then close durations, then close sizes, up to `budget`.
pub(super) fn pairs_to_compare(candidates: &[&Candidate], budget: u64) -> Vec<(usize, usize)> {
    let sizes: Vec<(i64, &str)> = candidates
        .iter()
        .map(|f| (f.size, f.path.as_str()))
        .collect();
    let hashes: Vec<Option<u64>> = candidates
        .iter()
        .map(|f| f.phash.as_deref().and_then(gallery_matches::parse_hash))
        .collect();
    let durations: Vec<Option<i64>> = candidates.iter().map(|f| f.duration_ms).collect();
    let mut pairs = near_hash_pairs(&hashes, budget as usize);
    let mut compared: HashSet<(usize, usize)> = pairs.iter().copied().collect();
    for pair in near_duration_pairs(&durations, budget as usize - pairs.len()) {
        if compared.insert(pair) {
            pairs.push(pair);
        }
    }
    pairs.extend(
        comparison_pairs(&sizes, budget - pairs.len() as u64)
            .into_iter()
            .filter(|pair| !compared.contains(pair)),
    );
    pairs
}

pub(super) fn same_file_picture(
    (a, left): (&Candidate, &Signature),
    (b, right): (&Candidate, &Signature),
    threshold: f64,
) -> bool {
    // A shape group chains sizes, so its ends can be further apart than one step.
    let ratio = (a.width as f64 / a.height as f64) / (b.width as f64 / b.height as f64);
    // A thumbnail differs from its original as much as a site's preview does.
    let thumbnail = a.thumbnail.is_some() || b.thumbnail.is_some();
    if (a.width, a.height) == (b.width, b.height) && !thumbnail {
        // Two encodings of one picture (a PNG and a JPEG) differ on average as much as two sizes
        // do; a retouch still moves single samples past `MAX_SAMPLE_DIFFERENCE`.
        same_picture(left, right, threshold.max(gallery_matches::MAX_PIXEL_DIFFERENCE))
            // Two encodings of one clip at one size differ as much as two sizes do.
            || (matches!(left, Signature::Video(_)) && same_rescaled_picture(left, right))
    } else {
        (ratio - 1.0).abs() <= gallery_matches::MAX_RATIO_DIFFERENCE
            && same_rescaled_picture(left, right)
    }
}
