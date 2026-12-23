//! Adopting site keys written by another device into this device's sites.

use super::*;

/// The host a site's posts live on: `www.` and `api.` name the same site as the bare host.
pub(super) fn post_host(address: &str) -> Option<String> {
    let host = reqwest::Url::parse(address)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    Some(host.strip_prefix("api.").unwrap_or(host).to_owned())
}

pub(super) const SITE_KEY_COLUMNS: [(&str, &str); 3] = [
    ("file_tags", "source"),
    ("favorite_items", "provider"),
    ("file_post_relations", "source"),
];

pub(super) fn foreign_site_keys(
    c: &rusqlite::Connection,
) -> Result<std::collections::BTreeSet<String>> {
    let known = c
        .prepare("SELECT id FROM user_booru_sites WHERE user_id = ?1")?
        .query_map([OWNER_ID], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    let mut foreign = std::collections::BTreeSet::new();
    for (table, column) in SITE_KEY_COLUMNS {
        // DISTINCT reads the primary-key index, far smaller than the table.
        let mut keys = c.prepare(&format!("SELECT DISTINCT {column} FROM {table}"))?;
        for key in keys.query_map([], |r| r.get::<_, String>(0))? {
            let key = key?;
            if !known.contains(&key) && uuid::Uuid::parse_str(&key).is_ok() {
                foreign.insert(key);
            }
        }
    }
    Ok(foreign)
}

/// Tags, favorites and relations can carry the random id another device gave a site, which
/// names no site here. Each such key moves to the key of the site at the same address, found from
/// a post address saved with it; a site configured here wins over the preset of that address.
/// A row the site's key already has is a duplicate and goes, except that a favorite keeps the
/// older of the two saves, so a copy downloaded again does not replace the original.
pub(crate) fn adopt_foreign_site_keys(c: &rusqlite::Connection) -> Result<()> {
    adopt_site_keys(c, foreign_site_keys(c)?)
}

/// Runs [`adopt_foreign_site_keys`] once the app has started. Finding the keys reads every tag,
/// seconds on a large library that is not in the file cache, so it holds up no screen.
pub(crate) async fn adopt_foreign_site_keys_in_background(db: &Database) -> Result<()> {
    let foreign = db.background_read(foreign_site_keys).await?;
    db.call(move |c| {
        let tx = c.transaction()?;
        adopt_site_keys(&tx, foreign)?;
        tx.commit()?;
        Ok(())
    })
    .await
}

pub(super) fn adopt_site_keys(
    c: &rusqlite::Connection,
    foreign: std::collections::BTreeSet<String>,
) -> Result<()> {
    if foreign.is_empty() {
        return Ok(());
    }
    let mut sites =
        c.prepare("SELECT id, preset_key, base_url FROM user_booru_sites WHERE user_id = ?1")?;
    let sites = sites
        .query_map([OWNER_ID], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_host = std::collections::HashMap::new();
    for preset in presets().as_array().into_iter().flatten() {
        if let (Some(key), Some(host)) = (
            preset["key"].as_str(),
            preset["baseUrl"].as_str().and_then(post_host),
        ) {
            by_host.insert(host, key.to_owned());
        }
    }
    for (id, preset, base) in sites {
        if let Some(host) = post_host(&base) {
            by_host.insert(host, preset.unwrap_or(id));
        }
    }
    for key in foreign {
        let source: Option<String> = c
            .query_row(
                "SELECT source_url FROM file_tags WHERE source = ?1 AND source_url IS NOT NULL
                 UNION ALL SELECT source_url FROM favorite_items WHERE provider = ?1 AND source_url IS NOT NULL
                 LIMIT 1",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        let Some(target) = source
            .as_deref()
            .and_then(post_host)
            .and_then(|h| by_host.get(&h))
        else {
            continue;
        };
        c.execute(
            "UPDATE favorite_items AS kept SET file_path = old.file_path, created_at = old.created_at
             FROM favorite_items AS old
             WHERE kept.provider = ?2 AND old.provider = ?1 AND old.user_id IS kept.user_id
               AND old.remote_id = kept.remote_id AND old.created_at < kept.created_at",
            params![key, target],
        )?;
        for (table, column) in SITE_KEY_COLUMNS {
            c.execute(
                &format!("UPDATE OR IGNORE {table} SET {column} = ?2 WHERE {column} = ?1"),
                params![key, target],
            )?;
            c.execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [&key])?;
        }
    }
    Ok(())
}
