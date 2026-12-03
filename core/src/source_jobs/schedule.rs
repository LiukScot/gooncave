//! When each provider may search next: rate-limit waits, due times and progress.

use super::*;

/// How long automatic searches with a provider stop after it reports a request limit.
/// SauceNAO sends no reset time: its 30-second window is waited out, and any other
/// limit is checked again hourly, which costs one refused request an hour.
pub(super) fn limit_wait(error: &str) -> Option<Duration> {
    match error {
        source_remote::SAUCE_SHORT_LIMIT => Some(Duration::from_secs(30)),
        source_remote::SAUCE_DAILY_LIMIT | source_remote::REQUEST_LIMIT => {
            Some(Duration::from_secs(60 * 60))
        }
        _ => None,
    }
}

/// Whether run `r` counts: one that only hit a request limit does not. `?4` is [`limits`].
pub(super) const COUNTS: &str = "coalesce(r.error,'') NOT IN (SELECT value FROM json_each(?4))";

/// Whether file `f` already has tags from a target site. `?2` is [`automatic_targets`].
pub(super) const FOUND: &str = "EXISTS(SELECT 1 FROM file_tags ft WHERE ft.file_id=f.id AND lower(ft.source) IN (SELECT lower(value) FROM json_each(?2)) AND ft.source_url IS NOT NULL)";

pub(super) fn limits() -> String {
    json!([
        source_remote::REQUEST_LIMIT,
        source_remote::SAUCE_DAILY_LIMIT,
        source_remote::SAUCE_SHORT_LIMIT
    ])
    .to_string()
}

/// The SQL condition for an automatic search of file `f`, on this device and without a target,
/// with provider `provider` at the time `at`, both SQL expressions: it searches daily, for a week
/// from its first run. SauceNAO waits for a Fluffle run, so its quota goes to files Fluffle could
/// not match.
pub(super) fn due(provider: &str, at: &str) -> String {
    // `NOT BETWEEN`, not an OR of two dates: the OR lets SQLite pick the (provider, created_at)
    // index and read every run of that provider for each file, seconds on a large library.
    format!(
        "NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.provider={provider} AND {COUNTS}
            AND r.created_at NOT BETWEEN strftime('%Y-%m-%dT%H:%M:%fZ',{at},'-7 days') AND strftime('%Y-%m-%dT%H:%M:%fZ',{at},'-1 day'))
        AND ({provider}<>'SAUCENAO' OR EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.provider='FLUFFLE' AND {COUNTS}))"
    )
}

/// The earliest time a provider is [`due`] for file `f`, as an SQL expression, `NULL` when none
/// has a search left. `?3` is [`ready`].
pub(super) fn next_due() -> String {
    // Between runs only the passing of a day makes a provider due, so one time is enough to try.
    // The first condition is part of `due`: it skips a finished week after reading one run.
    // `LIMIT -1` makes SQLite work out each time once, and `+` keeps it off the index named in `due`.
    format!(
        "(SELECT min(next.at) FROM (SELECT p.key AS provider,max(p.value,coalesce(
            (SELECT strftime('%Y-%m-%dT%H:%M:%fZ',max(+r.created_at),'+1 day') FROM provider_runs r
                WHERE r.file_id=f.id AND r.provider=p.key AND {COUNTS}),p.value)) AS at FROM json_each(?3) p
            WHERE NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.provider=p.key AND {COUNTS}
                AND +r.created_at<strftime('%Y-%m-%dT%H:%M:%fZ','now','-7 days')) LIMIT -1) next WHERE {})",
        due("next.provider", "next.at")
    )
}

/// The providers automatic searches can use, each with how long its request limit still holds.
pub(super) async fn usable_providers(db: &Database) -> Vec<(&'static str, Duration)> {
    let sauce_ready = match key(db).await {
        Ok(key) => key.is_some_and(|k| !k.is_empty()),
        Err(error) => {
            eprintln!("Cannot read SauceNAO settings: {error}");
            false
        }
    };
    let now = tokio::time::Instant::now();
    let mut paused = db.sources.paused();
    paused.retain(|_, until| *until > now);
    ["FLUFFLE", "SAUCENAO"]
        .into_iter()
        .filter(|p| *p != "SAUCENAO" || sauce_ready)
        .map(|p| {
            (
                p,
                paused.get(p).map_or(Duration::ZERO, |until| *until - now),
            )
        })
        .collect()
}

/// From when automatic searches can use each provider, for [`next_search`] and [`progress`].
pub(crate) async fn ready(db: &Database) -> String {
    let now = SystemTime::now();
    let from = usable_providers(db)
        .await
        .into_iter()
        .map(|(provider, wait)| (provider, iso_millis(now + wait)))
        .collect::<HashMap<_, _>>();
    json!(from).to_string()
}

/// What automatic search does next with a file: `{"state":"scheduled","at":…}`, or a `state` of
/// `running`, `off` (no target site), `found`, `away` (the original is on another device) or
/// `expired` (no provider has a search left). `at` is the earliest time; the search then waits
/// for those of older files. `Null` when the file is not in the library.
pub(crate) fn next_search(c: &rusqlite::Connection, id: &str, ready: &str) -> Result<Value> {
    let targets = automatic_targets(c)?;
    let row = c
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.status IN ('RUNNING','PENDING')),
                {FOUND},f.location_type='LOCAL',{}
                FROM files f JOIN library_folders folders ON folders.id=f.folder_id WHERE f.id=?5 AND folders.user_id=?1", next_due()),
            rusqlite::params![OWNER_ID, targets.to_string(), ready, limits(), id],
            |r| {
                Ok((
                    r.get::<_, bool>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    Ok(match row {
        None => Value::Null,
        Some((true, ..)) => json!({"state":"running"}),
        Some(_) if targets == json!([]) => json!({"state":"off"}),
        Some((_, true, ..)) => json!({"state":"found"}),
        Some((_, _, false, _)) => json!({"state":"away"}),
        Some((.., Some(at))) => json!({"state":"scheduled","at":at}),
        Some(_) => json!({"state":"expired"}),
    })
}

/// How many files on this device have a target, have no search left (`failed`) or can still be
/// searched (`pending`).
pub(crate) fn progress(c: &rusqlite::Connection, ready: &str) -> Result<Value> {
    let targets = automatic_targets(c)?.to_string();
    let (total, matched, failed) = c.query_row(
        &format!("SELECT count(*),coalesce(sum(found),0),coalesce(sum(NOT found AND {} IS NULL),0)
            FROM (SELECT f.id,{FOUND} AS found FROM files f JOIN library_folders folders ON folders.id=f.folder_id
                WHERE folders.user_id=?1 AND f.location_type='LOCAL' LIMIT -1) f", next_due()),
        rusqlite::params![OWNER_ID, targets, ready, limits()],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
    )?;
    Ok(json!({"total":total,"matched":matched,"pending":total-matched-failed,"failed":failed}))
}
