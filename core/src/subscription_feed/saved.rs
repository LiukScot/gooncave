//! Saved feed pages and the searches still open.

use super::*;

/// The place after the last post shown: the feed is ordered by date, newest first, then by site
/// and post ID.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    pub(super) at: i64,
    pub(super) site: String,
    pub(super) id: String,
}
impl Key {
    pub(super) fn top() -> Self {
        Self {
            at: i64::MAX,
            site: String::new(),
            id: String::new(),
        }
    }
    pub(super) fn decode(raw: &str) -> Result<Self> {
        let invalid = || Error::Invalid("This feed position is not valid. Reload the feed.".into());
        if raw.len() > 1000 {
            return Err(invalid());
        }
        let bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| invalid())?;
        serde_json::from_slice(&bytes).map_err(|_| invalid())
    }
    pub(super) fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).unwrap())
    }
}
pub(super) fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}
pub(super) type SavedPage = (Vec<(Key, Value)>, Option<i64>);
/// Posts after `key` down to the oldest saved date of a search that may have older posts
/// (`floor`), at most `limit + 1`, and that floor.
pub(super) fn saved_page(
    c: &Connection,
    sites: &[String],
    key: &Key,
    limit: usize,
    unread: bool,
) -> Result<SavedPage> {
    let ids = placeholders(sites.len());
    let floor: Option<i64> = c.query_row(
        &format!(
            "SELECT max(tail_at) FROM subscription_searches
             WHERE site_id IN ({ids}) AND done=0 AND tail_at IS NOT NULL"
        ),
        params_from_iter(sites),
        |r| r.get(0),
    )?;
    let unread = if unread {
        "AND NOT EXISTS(SELECT 1 FROM read_marks m WHERE m.scope='post' AND m.user_id=?
            AND m.item_key=p.site_id||':'||p.remote_id)"
    } else {
        ""
    };
    let mut args: Vec<rusqlite::types::Value> = sites.iter().cloned().map(Into::into).collect();
    args.extend([
        key.at.into(),
        key.at.into(),
        key.site.clone().into(),
        key.at.into(),
        key.site.clone().into(),
        key.id.clone().into(),
        floor.unwrap_or(i64::MIN).into(),
    ]);
    if !unread.is_empty() {
        args.push(OWNER_ID.to_owned().into());
    }
    args.push((limit as i64 + 1).into());
    let mut s = c.prepare(&format!(
        "SELECT site_id,remote_id,sort_at,post FROM subscription_posts p
         WHERE site_id IN ({ids})
           AND (sort_at<? OR (sort_at=? AND site_id>?) OR (sort_at=? AND site_id=? AND remote_id>?))
           AND sort_at>=? {unread}
         ORDER BY sort_at DESC, site_id, remote_id LIMIT ?"
    ))?;
    let rows = s
        .query_map(params_from_iter(args), |r| {
            Ok((
                Key {
                    site: r.get(0)?,
                    id: r.get(1)?,
                    at: r.get(2)?,
                },
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let posts = rows
        .into_iter()
        .map(|(key, post)| Ok((key, serde_json::from_str(&post).map_err(|_| damaged())?)))
        .collect::<Result<Vec<_>>>()?;
    Ok((posts, floor))
}
/// The searches that may have older posts, highest oldest date first.
pub(super) fn open_searches(c: &Connection, sites: &[Site]) -> Result<Vec<Row>> {
    let ids = sites.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    let mut s = c.prepare(&format!(
        "SELECT site_id,query,head,tail,tail_at,synced_at FROM subscription_searches
         WHERE site_id IN ({}) AND done=0 AND tail_at IS NOT NULL ORDER BY tail_at DESC",
        placeholders(ids.len())
    ))?;
    let rows = s
        .query_map(params_from_iter(&ids), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(site, query, head, tail, tail_at, synced_at)| {
            Ok(Row {
                site: ids.iter().position(|id| *id == site).unwrap(),
                query: serde_json::from_str(&query).map_err(|_| damaged())?,
                head: serde_json::from_str(&head).map_err(|_| damaged())?,
                tail: serde_json::from_str(&tail).map_err(|_| damaged())?,
                tail_at: Some(tail_at),
                synced_at,
            })
        })
        .collect()
}

#[derive(Default)]
pub(super) struct FeedQuery {
    pub(super) limit: usize,
    pub(super) cursor: Option<Key>,
    pub(super) sites: Option<HashSet<String>>,
    pub(super) unread: bool,
}
pub(super) fn feed_query(q: &HashMap<String, String>) -> Result<FeedQuery> {
    let limit = q
        .get("limit")
        .map(|s| {
            s.parse::<usize>()
                .ok()
                .filter(|n| (1..=100).contains(n))
                .ok_or_else(|| Error::Invalid("limit must be from 1 through 100.".into()))
        })
        .transpose()?
        .unwrap_or(subs::PAGE_SIZE);
    let sites = match q.get("sites") {
        Some(raw) if raw.len() <= 2000 => Some(
            raw.split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
        Some(_) => return Err(Error::Invalid("The site selection is too long.".into())),
        None => None,
    };
    Ok(FeedQuery {
        limit,
        cursor: q
            .get("cursor")
            .filter(|s| !s.is_empty())
            .map(|s| Key::decode(s))
            .transpose()?,
        sites,
        unread: q.get("unread").is_some_and(|v| v == "1" || v == "true"),
    })
}
