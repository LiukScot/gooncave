//! What GoonCave can do with a site's saved credentials: read posts, change favorites and use
//! the saved sign-in. Each is `ok`, `missing` (a credential is not saved), `refused` (the site
//! said no) or `unchecked`; `null` where the site has no such thing.

use super::*;
use crate::booru_favorites;

fn state(state: &str, message: Option<String>) -> Value {
    json!({"state": state, "message": message})
}
fn signs_in(site: &Site) -> bool {
    matches!(site.engine.as_str(), "gelbooru" | "furaffinity")
}
fn blank(value: &Option<String>) -> bool {
    value.as_ref().is_none_or(|s| s.is_empty())
}

/// What an answer of the site says about one line. `None` when it says nothing about the
/// credentials: the site did not answer (offline, down, a pause it asked for, no connection), it
/// does not have the post, it found the search too long, or the request was never sent.
fn answered<T>(outcome: &Result<T>) -> Option<(&'static str, Option<String>)> {
    match outcome {
        Ok(_) => Some(("ok", None)),
        Err(e @ Error::Remote(message))
            if !booru_http::site_unavailable(e)
                && !booru_http::is_not_found(e)
                && message != booru_http::SEARCH_REFUSED =>
        {
            let state = if message == booru_engines::NEEDS_KEY {
                "missing"
            } else {
                "refused"
            };
            Some((state, Some(message.clone())))
        }
        Err(_) => None,
    }
}

/// The line as a check shows it: what `answered` makes of it, or `unchecked` with the reason.
fn checked<T>(outcome: &Result<T>) -> Value {
    match (answered(outcome), outcome) {
        (Some((s, message)), _) => state(s, message),
        (None, Err(e)) => state("unchecked", Some(e.to_string())),
        (None, Ok(_)) => state("ok", None),
    }
}

/// Keeps what a request GoonCave made anyway says about `line` (`read`, `favorites` or
/// `login`) of a site. A failure to keep it is logged and never fails the request itself.
pub(crate) async fn record<T>(db: &Database, site: &Site, line: &'static str, outcome: &Result<T>) {
    if let Some((state, message)) = answered(outcome) {
        store(db, site, vec![(line, state, message)]).await;
    }
}

/// Adds or removes a favorite on the site, and keeps what the answer says about favorites.
/// Every path that changes a favorite on a site goes through here.
pub(crate) async fn favorite(
    db: &Database,
    t: &booru_http::Transport,
    site: &Site,
    id: &str,
    desired: bool,
) -> Result<()> {
    let done = booru_favorites::set(t, site, id, desired).await;
    record(db, site, "favorites", &done).await;
    done
}

/// Keeps every line a check of the site answered; a line it could not check keeps what it had.
pub(crate) async fn record_check(db: &Database, site: &Site, access: &Value) {
    let lines = ["read", "favorites", "login"]
        .into_iter()
        .filter_map(|line| {
            let state = access[line]["state"].as_str()?;
            let state = ["ok", "missing", "refused"]
                .into_iter()
                .find(|s| *s == state)?;
            Some((
                line,
                state,
                access[line]["message"].as_str().map(str::to_owned),
            ))
        })
        .collect();
    store(db, site, lines).await;
}

/// Saves while `site` is as the request found it: an answer that arrives after its address or
/// credentials changed was about the old ones.
async fn store(
    db: &Database,
    site: &Site,
    lines: Vec<(&'static str, &'static str, Option<String>)>,
) {
    if lines.is_empty() {
        return;
    }
    let id = site.id.clone();
    let updated = site.public["updatedAt"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let saved = db
        .call(move |c| {
            let tx = c.transaction()?;
            for (line, state, message) in lines {
                tx.execute(
                    "INSERT INTO site_access (site_id,line,state,message,checked_at) \
                     SELECT ?1,?2,?3,?4,unixepoch() WHERE EXISTS (SELECT 1 FROM user_booru_sites WHERE id=?1 AND updated_at=?5) \
                     ON CONFLICT(site_id,line) DO UPDATE SET state=excluded.state,message=excluded.message,checked_at=excluded.checked_at",
                    params![id, line, state, message, updated],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await;
    if let Err(e) = saved {
        eprintln!("[developer] GoonCave could not keep what a site answered about its access: {e}");
    }
}

/// Forgets what a site answered, after its credentials change: it was about the old ones.
pub(crate) fn forget(c: &rusqlite::Connection, site_id: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM site_access WHERE site_id=?1", [site_id])?;
    Ok(())
}

/// What the site last answered over what the credentials show: a credential known to be
/// missing wins, since the answer may predate its removal.
pub(crate) async fn known(db: &Database, sites: &mut [Site]) -> Result<()> {
    let rows = db
        .call(|c| {
            let mut s = c.prepare("SELECT site_id,line,state,message FROM site_access")?;
            let rows = s
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    for (site_id, line, saved, message) in rows {
        let Some(site) = sites.iter_mut().find(|s| s.id == site_id) else {
            continue;
        };
        let current = &mut site.public["access"][line.as_str()];
        if current.is_null() || current["state"] == "missing" {
            continue;
        }
        *current = state(&saved, message);
    }
    Ok(())
}

/// What the saved credentials show without asking the site.
pub(crate) fn offline(site: &Site) -> Value {
    let favorites =
        booru_favorites::supported(&site.engine).then(|| {
            match booru_favorites::missing(site, true) {
                Some(message) => state("missing", Some(message)),
                None => state("unchecked", None),
            }
        });
    let login = signs_in(site).then(|| match blank(&site.cookie) {
        true => state("missing", Some("Not signed in.".into())),
        false => state("unchecked", None),
    });
    json!({"read": state("unchecked", None), "favorites": favorites, "login": login})
}

/// Asks the site: one search, then the account page when a sign-in is saved. The sign-in is
/// checked on its own, so a failed search does not read as a failed sign-in.
pub(crate) async fn check(t: &booru_http::Transport, site: &Site) -> Value {
    let search = booru_engines::search(t, site, &booru_engines::Search::default()).await;
    let read = checked(&search);
    let login = match (signs_in(site), blank(&site.cookie), &search) {
        (false, _, _) => Value::Null,
        (true, true, _) => state("missing", Some("Not signed in.".into())),
        // FurAffinity checks the session on a post page, so it needs a post from the search.
        (true, false, Err(_)) if site.engine == "furaffinity" => state(
            "unchecked",
            Some("Not checked, because reading posts failed.".into()),
        ),
        (true, false, search) => {
            let posts = search.as_deref().unwrap_or_default();
            checked(&booru_engines::check_cookie(t, site, posts).await)
        }
    };
    let favorites = booru_favorites::supported(&site.engine).then(|| {
        if let Some(message) = booru_favorites::missing(site, true) {
            return state("missing", Some(message));
        }
        if search.is_err() {
            return state(
                "unchecked",
                Some("Not checked, because reading posts failed.".into()),
            );
        }
        match login["state"].as_str() {
            Some("refused") => state(
                "refused",
                Some("Sign in again to add and remove favorites.".into()),
            ),
            Some("unchecked") => state("unchecked", None),
            _ => state("ok", None),
        }
    });
    json!({"read": read, "favorites": favorites, "login": login})
}

#[cfg(test)]
mod tests;
