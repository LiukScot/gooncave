//! How this device names sites and files in the shared folder.

use super::*;

pub(super) struct SiteRow {
    pub(super) id: String,
    pub(super) preset: Option<String>,
    pub(super) base: String,
}

/// Translates between this device's site ids and keys every device shares.
pub(super) struct Sites(pub(super) Vec<SiteRow>);

impl Sites {
    pub(super) fn load(c: &Connection) -> Result<Self> {
        let mut statement =
            c.prepare("SELECT id, preset_key, base_url FROM user_booru_sites WHERE user_id = ?1")?;
        let rows = statement
            .query_map([OWNER_ID], |r| {
                Ok(SiteRow {
                    id: r.get(0)?,
                    preset: r.get(1)?,
                    base: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Self(rows))
    }

    pub(super) fn shared(site: &SiteRow) -> String {
        site.preset
            .clone()
            .unwrap_or_else(|| format!("url:{}", site.base))
    }

    /// A tag source, relation source or favorite provider may name a site by its random id;
    /// everything else (preset keys, `MANUAL`, `WD14`) is already shared.
    pub(super) fn share_token(&self, token: &str) -> String {
        match self.0.iter().find(|s| s.id == token) {
            Some(site) => Self::shared(site),
            None => token.to_owned(),
        }
    }

    pub(super) fn local_token(&self, token: &str) -> Option<String> {
        match token.strip_prefix("url:") {
            Some(base) => self.0.iter().find(|s| s.base == base).map(|s| s.id.clone()),
            None => Some(token.to_owned()),
        }
    }

    pub(super) fn share_id(&self, id: &str) -> Option<String> {
        self.0.iter().find(|s| s.id == id).map(Self::shared)
    }

    pub(super) fn local_id(&self, shared: &str) -> Option<String> {
        self.0
            .iter()
            .find(|s| Self::shared(s) == shared)
            .map(|s| s.id.clone())
    }

    /// Like [`Self::local_id`], but a device that added a site by hand names it by its
    /// address, also where this device has it as a preset.
    pub(super) fn post_site(&self, shared: &str) -> Option<String> {
        self.local_id(shared).or_else(|| {
            let base = shared.strip_prefix("url:")?;
            self.0.iter().find(|s| s.base == base).map(|s| s.id.clone())
        })
    }

    /// The key this device exports for a post record that another device names by the address
    /// of a site this device shares under another name.
    pub(super) fn own_post_key(&self, parts: &[String]) -> Option<String> {
        let own = self.share_id(&self.post_site(parts.first()?)?)?;
        (own != parts[0]).then(|| {
            let mut parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            parts[0] = &own;
            key(&parts)
        })
    }
}

/// What this device has: its files by hash and its sites.
pub(crate) struct Device {
    pub(super) files: HashMap<String, Vec<(String, String)>>,
    pub(super) sites: Sites,
    /// Files whose original another device can get: the sync folder held it at the last
    /// listing, or a booru favorite has it.
    pub(super) reachable: HashSet<String>,
    /// Files the folder already has a file record of, from this device or another.
    pub(super) known: HashSet<String>,
}

impl Device {
    pub(crate) fn load(c: &Connection) -> Result<Self> {
        let mut files: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut statement = c.prepare(
            "SELECT f.sha256, f.id, f.path FROM files f JOIN library_folders lf ON lf.id = f.folder_id
             ORDER BY f.created_at, f.id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            files
                .entry(row.get(0)?)
                .or_default()
                .push((row.get(1)?, row.get(2)?));
        }
        Ok(Self {
            files,
            sites: Sites::load(c)?,
            reachable: HashSet::new(),
            known: HashSet::new(),
        })
    }

    /// [`Device::load`] plus what decides which files the folder may hear of.
    pub(super) fn load_sharing(c: &Connection) -> Result<Self> {
        fn hashes(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<HashSet<String>> {
            let mut statement = c.prepare(sql)?;
            let found = statement
                .query_map(p, |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(found)
        }
        Ok(Self {
            reachable: hashes(
                c,
                "SELECT sha256 FROM sync_folder_originals
                 UNION SELECT f.sha256 FROM favorite_items fav JOIN files f ON f.path = fav.file_path
                   WHERE fav.user_id = ?1
                 UNION SELECT json_extract(data, '$.sha256') FROM sync_records
                   WHERE kind = 'favorite' AND json_extract(data, '$.sha256') IS NOT NULL",
                [OWNER_ID],
            )?,
            known: hashes(
                c,
                "SELECT json_extract(record_key, '$[0]') FROM sync_records WHERE kind = 'file'",
                [],
            )?,
            ..Self::load(c)?
        })
    }

    /// Whether this file's records may leave the device. A file whose original no other device
    /// can get, and that the folder has never heard of, stays private: its records are neither
    /// shared nor counted as deleted, until its original reaches the folder.
    pub(super) fn shares(&self, sha: &str) -> bool {
        self.reachable.contains(sha) || self.known.contains(sha)
    }

    /// Whether a record missing from this device's export was deleted here, rather than
    /// belonging to a file or site this device does not have.
    pub(super) fn holds(&self, kind: &str, key: &[String]) -> bool {
        let has_file = |i: usize| key.get(i).is_some_and(|sha| self.files.contains_key(sha));
        let has_token = |i: usize| {
            key.get(i)
                .is_some_and(|t| self.sites.local_token(t).is_some())
        };
        match kind {
            "file" | "suppression" | "vote" | "source" | "read_file" | "opened_file" => has_file(0),
            "tag" => has_file(0) && has_token(2),
            "relation" => has_file(0) && has_token(1),
            _ if POST_KINDS.contains(&kind) => key
                .first()
                .is_some_and(|s| self.sites.post_site(s).is_some()),
            "favorite" => has_token(0),
            _ => true,
        }
    }
}
