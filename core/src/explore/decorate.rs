//! Decorating search results with signed media links, library copies and alternates.

use super::*;

/// Whether the browser loads this site's full files through the core too. Thumbnails and samples
/// of every site go through it, so the cache keeps them; FurAffinity's files need its cookies.
pub(super) fn proxied(site: &Site) -> bool {
    site.engine == "furaffinity"
}
pub(crate) async fn decorate(
    db: &Database,
    site: &Site,
    mut posts: Vec<Value>,
    key: &[u8],
) -> Result<Vec<Value>> {
    let mut posts = db
        .call(move |c| {
            crate::tags::categorize_general(c, &mut posts)?;
            Ok(posts)
        })
        .await?;
    let keys: Vec<String> = posts
        .iter()
        .map(|p| format!("{}:{}", site.id, p["remoteId"].as_str().unwrap()))
        .collect();
    let read=db.call(move|c|{if keys.is_empty(){return Ok(HashSet::new());}let placeholders=vec!["?";keys.len()].join(",");
 let mut values=vec![OWNER_ID.to_owned()];values.extend(keys);
 let mut s=c.prepare(&format!("SELECT item_key FROM read_marks WHERE user_id=? AND scope='post' AND item_key IN ({placeholders})"))?;
 let rows=s.query_map(rusqlite::params_from_iter(values),|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?;Ok(rows)}).await?;
    let provider = crate::booru_favorites::provider(site);
    let ids: Vec<String> = posts
        .iter()
        .map(|p| p["remoteId"].as_str().unwrap().to_owned())
        .collect();
    let key_site = site.id.clone();
    let (saved, declined) = db.call(move |c| {
        if ids.is_empty() { return Ok((HashMap::new(), HashSet::new())); }
        let declined = crate::favorites::declined(c, &key_site, &ids)?;
        let placeholders = vec!["?"; ids.len()].join(",");
        let mut values = vec![OWNER_ID.to_owned(), provider]; values.extend(ids);
        let mut s = c.prepare(&format!("SELECT fav.remote_id, f.id FROM favorite_items fav JOIN files f ON f.path=fav.file_path JOIN library_folders folders ON folders.id=f.folder_id WHERE fav.user_id=? AND fav.provider=? AND fav.remote_id IN ({placeholders})"))?;
        let rows = s.query_map(rusqlite::params_from_iter(values), |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<HashMap<_,_>>>()?; Ok((rows, declined))
    }).await?;
    for p in &mut posts {
        p["siteId"] = json!(site.id);
        p["favoriteDeclined"] = json!(declined.contains(p["remoteId"].as_str().unwrap()));
        p["siteName"] = json!(site.name);
        p["engine"] = json!(site.engine);
        p["sourceUrl"] = json!(booru_engines::post_url(
            site,
            p["remoteId"].as_str().unwrap()
        )?);
        p["read"] =
            json!(read.contains(&format!("{}:{}", site.id, p["remoteId"].as_str().unwrap())));
        let held = saved.get(p["remoteId"].as_str().unwrap());
        p["libraryFileId"] = json!(held);
        if p["favorited"].is_null() {
            p["favorited"] = json!(held.is_some());
        }
        p["matchPreviewUrl"] = signed(
            key,
            &site.id,
            if p["fileExt"] == "gif" {
                &p["fileUrl"]
            } else if !p["sampleUrl"].is_null() {
                &p["sampleUrl"]
            } else {
                &p["fileUrl"]
            },
        );
        let gif = p["fileExt"]
            .as_str()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
            || p["fileUrl"]
                .as_str()
                .and_then(|raw| Url::parse(raw).ok())
                .is_some_and(|url| crate::media::is_gif(std::path::Path::new(url.path())));
        if gif {
            p["motionThumbnailUrl"] = signed(key, &site.id, &p["fileUrl"])
                .as_str()
                .map_or(Value::Null, |link| json!(format!("{link}&motion=1")));
        }
        let fields: &[&str] = if proxied(site) {
            &["previewUrl", "sampleUrl", "fileUrl"]
        } else {
            &["previewUrl", "sampleUrl"]
        };
        for field in fields {
            p[*field] = signed(key, &site.id, &p[*field]);
        }
    }
    Ok(posts)
}
/// One post of each site in turn, each site in its own order. Every post is kept: FurAffinity
/// answers with its own page size, which can be larger than the one asked for.
pub(super) fn alternate(ids: &[String], by_site: &HashMap<String, Vec<Value>>) -> Vec<Value> {
    let longest = by_site.values().map(Vec::len).max().unwrap_or(0);
    (0..longest)
        .flat_map(|index| {
            ids.iter()
                .filter_map(move |id| by_site.get(id).and_then(|posts| posts.get(index)))
        })
        .cloned()
        .collect()
}
