//! Every shared record this device holds, one exporter per kind.

use super::{
    json_text, key, preferred_sites, Device, Records, SiteRow, Sites, KINDS, SHARED_SETTINGS,
};
use crate::{db::OWNER_ID, Error, Result};
use rusqlite::{Connection, Params, Row};
use serde_json::{json, Value};
use std::collections::HashSet;

/// Every shared record this device holds. Copies of one file share a record; the oldest copy
/// (or the latest vote, read mark or source) speaks for them.
pub(crate) fn export(c: &Connection, device: &Device) -> Result<Records> {
    export_kinds(c, device, &KINDS.iter().copied().collect(), None)
}

/// [`export`] limited to `kinds` and, for file kinds, to `files`: a JSON list of hashes.
pub(super) fn export_kinds(
    c: &Connection,
    device: &Device,
    kinds: &HashSet<&str>,
    files: Option<&str>,
) -> Result<Records> {
    let scope = Scope {
        c,
        sites: &device.sites,
        files,
    };
    let mut out = Out::default();
    for (kind, exporter) in EXPORTERS {
        if kinds.contains(kind) {
            exporter(&scope, &mut out)?;
        }
    }
    Ok(out.0)
}

type Exporter = fn(&Scope, &mut Out) -> Result<()>;

const EXPORTERS: &[(&str, Exporter)] = &[
    ("file", file),
    ("tag", tag),
    ("suppression", suppression),
    ("vote", vote),
    ("source", source),
    ("relation", relation),
    ("read_file", |x, out| read_mark(x, out, "read_file", "file")),
    ("opened_file", |x, out| {
        read_mark(x, out, "opened_file", "opened")
    }),
    ("read_post", read_post),
    ("pool", pool),
    ("favorite_choice", favorite_choice),
    ("favorite", favorite),
    ("setting", setting),
    ("site", site),
    ("alias", alias),
    ("wd14", wd14),
    ("trash", trash),
    ("replaced", replaced),
];

const JOINED: &str =
    "JOIN files f ON f.id = t.file_id JOIN library_folders lf ON lf.id = f.folder_id";

struct Scope<'a> {
    c: &'a Connection,
    sites: &'a Sites,
    /// A JSON list of hashes the file kinds are limited to; `None` exports every file.
    files: Option<&'a str>,
}

impl Scope<'_> {
    /// A condition keeping rows whose `column` is one of [`Scope::files`], bound to `?n`.
    fn only(&self, column: &str, n: usize) -> String {
        self.files.map_or("1".to_owned(), |_| {
            format!("{column} IN (SELECT value FROM json_each(?{n}))")
        })
    }

    /// Runs `sql`, whose `?1` is [`Scope::only`]'s list, and calls `each` on every row.
    fn file_rows(&self, sql: &str, each: impl FnMut(&Row) -> Result<()>) -> Result<()> {
        rows(self.c, sql, rusqlite::params_from_iter(self.files), each)
    }

    /// Runs `sql`, whose `?1` is the owner, and calls `each` on every row.
    fn owner_rows(&self, sql: &str, each: impl FnMut(&Row) -> Result<()>) -> Result<()> {
        rows(self.c, sql, [OWNER_ID], each)
    }
}

fn rows(
    c: &Connection,
    sql: &str,
    params: impl Params,
    mut each: impl FnMut(&Row) -> Result<()>,
) -> Result<()> {
    let mut s = c.prepare(sql)?;
    let mut rows = s.query(params)?;
    while let Some(r) = rows.next()? {
        each(r)?;
    }
    Ok(())
}

/// The records found so far.
#[derive(Default)]
struct Out(Records);

impl Out {
    /// Keeps the first record of each key, so the query order picks the copy that speaks.
    fn add(&mut self, kind: &str, key: String, data: Value) {
        self.0
            .entry((kind.to_owned(), key))
            .or_insert_with(|| data.to_string());
    }
}

fn file(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, f.media_type, f.size_bytes, f.width, f.height, CAST(round(f.duration_ms) AS INTEGER), f.phash,
           (SELECT MIN(other.gallery_at) FROM files other WHERE other.sha256 = f.sha256),
           (SELECT MAX(other.raised_at) FROM files other WHERE other.sha256 = f.sha256)
         FROM files f JOIN library_folders lf ON lf.id = f.folder_id WHERE {} ORDER BY f.created_at, f.id",
        x.only("f.sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let sha: String = r.get(0)?;
        let mut data = json!({"mediaType": r.get::<_, String>(1)?, "sizeBytes": r.get::<_, i64>(2)?,
            "width": r.get::<_, Option<i64>>(3)?, "height": r.get::<_, Option<i64>>(4)?,
            "durationMs": r.get::<_, Option<i64>>(5)?, "phash": r.get::<_, Option<String>>(6)?,
            "galleryAt": r.get::<_, Option<String>>(7)?});
        // Only when set, so the records of files never added again keep their old text.
        if let Some(raised) = r.get::<_, Option<String>>(8)? {
            data["raisedAt"] = raised.into();
        }
        out.add("file", key(&[&sha]), data);
        Ok(())
    })
}

fn tag(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, t.tag, t.source, t.category, t.score, t.source_url, t.canonical_tag
         FROM file_tags t {JOINED} WHERE {} ORDER BY f.created_at, f.id",
        x.only("f.sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let (sha, tag, source): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        out.add(
            "tag",
            key(&[&sha, &tag, &x.sites.share_token(&source)]),
            json!({"category": r.get::<_, String>(3)?,
            "score": r.get::<_, Option<f64>>(4)?, "sourceUrl": r.get::<_, Option<String>>(5)?, "canonical": r.get::<_, String>(6)?}),
        );
        Ok(())
    })
}

fn suppression(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, t.tag, t.created_at FROM file_tag_suppressions t {JOINED} WHERE {} ORDER BY f.created_at, f.id",
        x.only("f.sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let (sha, tag): (String, String) = (r.get(0)?, r.get(1)?);
        out.add(
            "suppression",
            key(&[&sha, &tag]),
            json!({"createdAt": r.get::<_, String>(2)?}),
        );
        Ok(())
    })
}

fn vote(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, t.score, t.last_vote_at FROM file_votes t {JOINED} WHERE {} ORDER BY t.last_vote_at DESC",
        x.only("f.sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let sha: String = r.get(0)?;
        out.add(
            "vote",
            key(&[&sha]),
            json!({"score": r.get::<_, i64>(1)?, "lastVoteAt": r.get::<_, String>(2)?}),
        );
        Ok(())
    })
}

fn source(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, t.provider, t.cached_hit, t.score, t.source_url, t.thumb_url, t.results, t.created_at, t.completed_at
         FROM provider_runs t {JOINED} WHERE t.status = 'COMPLETED' AND {} ORDER BY t.completed_at DESC, t.created_at DESC",
        x.only("f.sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let (sha, provider): (String, String) = (r.get(0)?, r.get(1)?);
        out.add(
            "source",
            key(&[&sha, &provider]),
            json!({"cachedHit": r.get::<_, bool>(2)?,
            "score": r.get::<_, Option<f64>>(3)?, "sourceUrl": r.get::<_, Option<String>>(4)?,
            "thumbUrl": r.get::<_, Option<String>>(5)?, "results": r.get::<_, Option<String>>(6)?,
            "createdAt": r.get::<_, String>(7)?, "completedAt": r.get::<_, Option<String>>(8)?}),
        );
        Ok(())
    })
}

fn relation(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, t.source, t.remote_id, t.parent_id, t.has_children, t.pool_ids
         FROM file_post_relations t {JOINED} WHERE {} ORDER BY f.created_at, f.id",
        x.only("f.sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let (sha, source): (String, String) = (r.get(0)?, r.get(1)?);
        out.add(
            "relation",
            key(&[&sha, &x.sites.share_token(&source)]),
            json!({"remoteId": r.get::<_, String>(2)?,
            "parentId": r.get::<_, Option<String>>(3)?, "hasChildren": r.get::<_, bool>(4)?, "poolIds": r.get::<_, Option<String>>(5)?}),
        );
        Ok(())
    })
}

/// Read marks of files in the `read_marks` scope `mark`, exported as `kind`.
fn read_mark(x: &Scope, out: &mut Out, kind: &str, mark: &str) -> Result<()> {
    let sql = format!(
        "SELECT f.sha256, m.read_at FROM read_marks m JOIN files f ON f.id = m.item_key
         JOIN library_folders lf ON lf.id = f.folder_id
         WHERE m.scope = '{mark}' AND m.user_id = ?1 AND {} ORDER BY m.read_at DESC",
        x.only("f.sha256", 2)
    );
    let params = rusqlite::params_from_iter(std::iter::once(OWNER_ID).chain(x.files));
    rows(x.c, &sql, params, |r| {
        let sha: String = r.get(0)?;
        out.add(
            kind,
            key(&[&sha]),
            json!({"readAt": r.get::<_, String>(1)?}),
        );
        Ok(())
    })
}

fn read_post(x: &Scope, out: &mut Out) -> Result<()> {
    x.owner_rows(
        "SELECT item_key, read_at, post FROM read_marks WHERE scope = 'post' AND user_id = ?1",
        |r| {
            let item: String = r.get(0)?;
            // A mark of a site deleted here is left behind; nothing on another device can match it.
            let Some((site, remote)) = item
                .split_once(':')
                .and_then(|(site, remote)| Some((x.sites.share_id(site)?, remote)))
            else {
                return Ok(());
            };
            let mut data = json!({"readAt": r.get::<_, String>(1)?});
            if let Some(post) = r.get::<_, Option<String>>(2)? {
                data["post"] = serde_json::from_str(&post).map_err(|e| {
                    Error::Storage(format!("Invalid saved history post {item}: {e}"))
                })?;
            }
            out.add("read_post", key(&[&site, remote]), data);
            Ok(())
        },
    )
}

fn pool(x: &Scope, out: &mut Out) -> Result<()> {
    for pool in crate::subscription_store::pools(x.c)? {
        // Like a read mark, a pool of a site deleted here is left behind.
        let Some(site) = x.sites.share_id(&pool.site_id) else {
            continue;
        };
        out.add(
            "pool",
            key(&[&site, &pool.pool_id]),
            json!({"siteName": pool.site_name, "name": pool.name,
            "postCount": pool.post_count, "coverUrl": pool.cover_url}),
        );
    }
    Ok(())
}

fn favorite_choice(x: &Scope, out: &mut Out) -> Result<()> {
    x.owner_rows(
        "SELECT site_id, remote_id, choice, changed_at FROM favorite_choices WHERE user_id = ?1",
        |r| {
            let Some(site) = x.sites.share_id(&r.get::<_, String>(0)?) else {
                return Ok(());
            };
            out.add(
                "favorite_choice",
                key(&[&site, &r.get::<_, String>(1)?]),
                json!({"choice": r.get::<_, String>(2)?, "changedAt": r.get::<_, String>(3)?}),
            );
            Ok(())
        },
    )
}

fn favorite(x: &Scope, out: &mut Out) -> Result<()> {
    x.owner_rows(
        "SELECT fav.provider, fav.remote_id, fav.source_url, fav.file_url, fav.created_at,
           (SELECT f.sha256 FROM files f WHERE f.path = fav.file_path ORDER BY f.created_at LIMIT 1)
         FROM favorite_items fav WHERE fav.user_id = ?1",
        |r| {
            let (provider, remote): (String, String) = (r.get(0)?, r.get(1)?);
            out.add(
                "favorite",
                key(&[&x.sites.share_token(&provider), &remote]),
                json!({"sourceUrl": r.get::<_, Option<String>>(2)?,
                "fileUrl": r.get::<_, Option<String>>(3)?, "createdAt": r.get::<_, String>(4)?, "sha256": r.get::<_, Option<String>>(5)?}),
            );
            Ok(())
        },
    )
}

fn setting(x: &Scope, out: &mut Out) -> Result<()> {
    x.owner_rows(
        "SELECT key, value FROM user_settings WHERE user_id = ?1",
        |r| {
            let name: String = r.get(0)?;
            if !SHARED_SETTINGS.contains(&name.as_str()) {
                return Ok(());
            }
            let mut value = json_text(&r.get::<_, String>(1)?, &format!("setting {name}"))?;
            if name == crate::duplicate_policy::SETTINGS_KEY {
                preferred_sites(&mut value, |token| Some(x.sites.share_token(token)));
            }
            out.add("setting", key(&[&name]), json!({"value": value}));
            Ok(())
        },
    )
}

fn site(x: &Scope, out: &mut Out) -> Result<()> {
    x.owner_rows(
        "SELECT name, engine, base_url, is_preset, preset_key, enabled, sort_order FROM user_booru_sites WHERE user_id = ?1",
        |r| {
            let site = SiteRow {
                id: String::new(),
                preset: r.get(4)?,
                base: r.get(2)?,
            };
            out.add(
                "site",
                key(&[&Sites::shared(&site)]),
                json!({"name": r.get::<_, String>(0)?, "engine": r.get::<_, String>(1)?,
                "baseUrl": site.base, "isPreset": r.get::<_, bool>(3)?, "presetKey": site.preset,
                "enabled": r.get::<_, bool>(5)?, "sortOrder": r.get::<_, i64>(6)?}),
            );
            Ok(())
        },
    )
}

fn alias(x: &Scope, out: &mut Out) -> Result<()> {
    rows(
        x.c,
        "SELECT antecedent, consequent FROM tag_aliases WHERE source = 'custom'",
        [],
        |r| {
            let antecedent: String = r.get(0)?;
            out.add(
                "alias",
                key(&[&antecedent]),
                json!({"consequent": r.get::<_, String>(1)?}),
            );
            Ok(())
        },
    )
}

fn wd14(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT sha256, model, results FROM wd14_results WHERE {}",
        x.only("sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let (sha, model): (String, String) = (r.get(0)?, r.get(1)?);
        out.add(
            "wd14",
            key(&[&sha, &model]),
            json!({"results": r.get::<_, String>(2)?}),
        );
        Ok(())
    })
}

fn trash(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT sha256, trashed_at FROM trash WHERE {}",
        x.only("sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let sha: String = r.get(0)?;
        out.add(
            "trash",
            key(&[&sha]),
            json!({"trashedAt": r.get::<_, String>(1)?}),
        );
        Ok(())
    })
}

fn replaced(x: &Scope, out: &mut Out) -> Result<()> {
    let sql = format!(
        "SELECT old_sha256, new_sha256, replaced_at FROM file_replacements WHERE {}",
        x.only("old_sha256", 1)
    );
    x.file_rows(&sql, |r| {
        let old: String = r.get(0)?;
        out.add(
            "replaced",
            key(&[&old]),
            json!({"sha256": r.get::<_, String>(1)?, "replacedAt": r.get::<_, String>(2)?}),
        );
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::{EXPORTERS, KINDS};
    use std::collections::HashSet;

    #[test]
    fn every_kind_has_one_exporter() {
        let exported: Vec<&str> = EXPORTERS.iter().map(|(kind, _)| *kind).collect();
        let unique: HashSet<&str> = exported.iter().copied().collect();
        assert_eq!(unique.len(), exported.len(), "a kind is exported twice");
        assert_eq!(unique, KINDS.iter().copied().collect::<HashSet<_>>());
    }
}
