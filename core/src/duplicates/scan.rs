//! The pieces of one duplicate scan: which files can stack, reading one shape group with its
//! cached signatures, building the missing ones, and joining the files that match into sets.

use super::*;

/// How many files the library holds, how many can stack, and their shape groups.
pub(super) struct Eligible {
    pub stamp: String,
    /// Whether REMOTE pictures are read through their thumbnail, for the whole scan.
    pub thumbnails: bool,
    pub total: i64,
    pub eligible: i64,
    pub groups: Vec<(String, Vec<(i64, i64)>)>,
}

pub(super) fn eligible(c: &Connection, media_type: Option<&'static str>) -> Result<Eligible> {
    let thumbnails = uses_thumbnails(c)?;
    let stamp = stamp_with(c, thumbnails)?;
    let readable = readable(thumbnails);
    let media = if media_type.is_some() {
        " AND f.media_type = ?1"
    } else {
        ""
    };
    // A trashed file is on its way out: it neither stacks with a live copy nor stays in place of one.
    let eligible = format!(
        "f.folder_id IN (SELECT id FROM library_folders) AND {readable}
        AND f.sha256 NOT IN (SELECT sha256 FROM trash){media}
        AND f.width IS NOT NULL AND f.width != 0 AND f.height IS NOT NULL AND f.height != 0 AND f.size_bytes > 0"
    );
    let total: i64 = c.query_row(
        "SELECT COUNT(*) FROM files f WHERE f.folder_id IN (SELECT id FROM library_folders)",
        [],
        |r| r.get(0),
    )?;
    let count: i64 = c.query_row(
        &format!("SELECT COUNT(*) FROM files f WHERE {eligible}"),
        rusqlite::params_from_iter(media_type),
        |r| r.get(0),
    )?;
    let mut statement = c.prepare(&format!(
        "SELECT f.media_type, f.width, f.height, COUNT(*) FROM files f WHERE {eligible}
         GROUP BY f.media_type, f.width, f.height"
    ))?;
    let sizes = statement
        .query_map(rusqlite::params_from_iter(media_type), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Eligible {
        stamp,
        thumbnails,
        total,
        eligible: count,
        groups: shape_groups(sizes),
    })
}

fn candidate(row: &rusqlite::Row) -> rusqlite::Result<Candidate> {
    let thumb: Option<String> = row.get("thumb_path")?;
    let remote = row.get::<_, String>("location_type")? == "REMOTE";
    let summary = json!({
        "id": row.get::<_, String>("id")?, "folderId": row.get::<_, String>("folder_id")?,
        "path": row.get::<_, String>("path")?, "mtime": row.get::<_, String>("mtime")?,
        "mediaType": row.get::<_, String>("media_type")?, "sizeBytes": row.get::<_, i64>("size_bytes")?,
        "width": row.get::<_, Option<i64>>("width")?, "height": row.get::<_, Option<i64>>("height")?,
        "durationMs": row.get::<_, Option<i64>>("duration_ms")?,
        "locationType": if remote { "REMOTE" } else { "LOCAL" },
        "thumbUrl": thumb.as_deref().and_then(|t| Path::new(t).file_name()).map(|n| format!("/thumbnails/{}", n.to_string_lossy())),
        "favoriteProviders": serde_json::from_str::<Value>(&row.get::<_, String>("favorite_providers")?)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?,
    });
    Ok(Candidate {
        id: row.get("id")?,
        folder: row.get("folder_path")?,
        sha256: row.get("sha256")?,
        kind: if row.get::<_, String>("media_type")? == "VIDEO" {
            MediaKind::Video
        } else {
            MediaKind::Image
        },
        size: row.get("size_bytes")?,
        path: row.get("path")?,
        duration_ms: row.get("duration_ms")?,
        width: row.get("width")?,
        height: row.get("height")?,
        phash: row.get("phash")?,
        thumbnail: if remote { thumb } else { None },
        summary,
    })
}

/// The files of one shape group, with their source runs, and the stored signatures still valid
/// for their content at `sample` size.
pub(super) fn shape_files(
    c: &Connection,
    kind: &str,
    shapes: &str,
    sample: u32,
    thumbnails: bool,
) -> Result<(Vec<Candidate>, HashMap<String, Signature>)> {
    let mut statement = c.prepare(&format!(
        "SELECT f.*, folders.path AS folder_path,
           (SELECT json_group_array(provider) FROM favorite_items fav WHERE fav.user_id = folders.user_id AND fav.file_path = f.path) AS favorite_providers
         FROM files f JOIN library_folders folders ON folders.id = f.folder_id
         WHERE f.media_type = ?1 AND f.width || 'x' || f.height IN (SELECT value FROM json_each(?2))
           AND f.size_bytes > 0 AND {}
           AND f.sha256 NOT IN (SELECT sha256 FROM trash)
         ORDER BY f.size_bytes, f.path",
        readable(thumbnails)
    ))?;
    let mut files = statement
        .query_map(params![kind, shapes], candidate)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut cached = HashMap::new();
    let mut lookup = c.prepare(
        "SELECT kind, data, source_hash FROM file_signatures WHERE file_id = ?1 AND sample_size = ?2",
    )?;
    for file in &files {
        let stored = lookup
            .query_row(params![file.id, sample], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .optional()?;
        let Some((kind, data, hash)) = stored else {
            continue;
        };
        if hash != file.source_hash() {
            continue;
        }
        if let Some(signature) = Signature::decode(&kind, &data) {
            cached.insert(file.id.clone(), signature);
        }
    }
    let mut summaries: Vec<Value> = files.iter().map(|f| f.summary.clone()).collect();
    crate::source_store::attach_runs(c, &mut summaries)?;
    for (file, summary) in files.iter_mut().zip(summaries) {
        file.summary = summary;
    }
    Ok((files, cached))
}

/// Builds the signatures `missing` lacks into `signatures` and stores them. Returns how many
/// files gave no signature; a cancelled scan counts none.
pub(super) async fn fill_signatures(
    db: &Database,
    missing: Vec<Candidate>,
    options: &Options,
    cancel: &AtomicBool,
    signatures: &mut HashMap<String, Signature>,
) -> Result<usize> {
    let mut built = futures_util::stream::iter(missing)
        .map(|file| async move {
            let signature = if cancel.load(Ordering::Relaxed) {
                None
            } else {
                build_signature(db, &file, options).await
            };
            (file, signature)
        })
        .buffer_unordered(SIGNATURE_CONCURRENCY);
    let (mut fresh, mut skipped) = (Vec::new(), 0);
    while let Some((file, signature)) = built.next().await {
        let Some(signature) = signature else {
            if !cancel.load(Ordering::Relaxed) {
                skipped += 1;
            }
            continue;
        };
        fresh.push((
            file.id.clone(),
            file.source_hash(),
            signature.kind(),
            signature.encode(),
        ));
        signatures.insert(file.id, signature);
    }
    drop(built);
    if !fresh.is_empty() {
        save_signatures(db, options.sample_size, fresh).await?;
    }
    Ok(skipped)
}

/// Joins the candidates whose pictures match into sets, comparing `pairs` until `comparisons`
/// reaches `max`. Returns the summaries of each set of two files or more, in candidate order.
pub(super) fn copy_sets(
    candidates: &[&Candidate],
    signatures: &HashMap<String, Signature>,
    pairs: Vec<(usize, usize)>,
    options: &Options,
    comparisons: &mut u64,
) -> Vec<Vec<Value>> {
    let mut parent: Vec<usize> = (0..candidates.len()).collect();
    for (i, j) in pairs {
        if *comparisons >= options.max_comparisons {
            break;
        }
        *comparisons += 1;
        let (a, b) = (candidates[i], candidates[j]);
        if same_file_picture(
            (a, &signatures[&a.id]),
            (b, &signatures[&b.id]),
            options.pixel_threshold,
        ) {
            let (a, b) = (find_root(&mut parent, i), find_root(&mut parent, j));
            parent[b] = a;
        }
    }
    let mut buckets: Vec<(usize, Vec<Value>)> = Vec::new();
    for (i, file) in candidates.iter().enumerate() {
        let root = find_root(&mut parent, i);
        match buckets.iter_mut().find(|(r, _)| *r == root) {
            Some((_, bucket)) => bucket.push(file.summary.clone()),
            None => buckets.push((root, vec![file.summary.clone()])),
        }
    }
    buckets
        .into_iter()
        .map(|(_, b)| b)
        .filter(|b| b.len() >= 2)
        .collect()
}
