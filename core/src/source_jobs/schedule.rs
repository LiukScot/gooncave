//! When each provider may search next: request limits, the order of the queue and progress.
//! See `adr/0016-file-source-retries.md`.

use super::*;

/// How long automatic searches with a provider stop after it reports a request limit or cannot
/// be reached. SauceNAO sends no reset time: its 30-second window is waited out, and any other
/// limit is checked again hourly, which costs one refused request an hour.
pub(super) fn limit_wait(error: &str) -> Option<Duration> {
    match error {
        source_remote::SAUCE_SHORT_LIMIT | source_remote::UNREACHABLE | source_remote::OFFLINE => {
            Some(SHORT_WINDOW)
        }
        source_remote::SAUCE_DAILY_LIMIT | source_remote::REQUEST_LIMIT => Some(LIMIT_RECHECK),
        _ => None,
    }
}

const SHORT_WINDOW: Duration = Duration::from_secs(30);
const LIMIT_RECHECK: Duration = Duration::from_secs(60 * 60);

/// Waits to apply after a SauceNAO answer, from the searches it says are left.
pub(super) fn quota_wait(quota: &source_remote::Quota) -> Option<Duration> {
    if quota.long == Some(0) {
        Some(LIMIT_RECHECK)
    } else if quota.short == Some(0) {
        Some(SHORT_WINDOW)
    } else {
        None
    }
}

/// SauceNAO searches of the day kept for files added later: searching files again stops here.
pub(super) const SAUCE_RESERVE: i64 = 20;

/// How long a SauceNAO count of searches left holds: its daily window. An older count is ignored,
/// so a day with few searches left does not stop searching files again for good.
const QUOTA_HOLDS: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether SauceNAO keeps its last searches of the day for new files, from its last answer and
/// when it came.
pub(super) fn keeps_reserve(last: Option<(source_remote::Quota, tokio::time::Instant)>) -> bool {
    last.filter(|(_, read)| read.elapsed() < QUOTA_HOLDS)
        .and_then(|(quota, _)| quota.long)
        .is_some_and(|left| left <= SAUCE_RESERVE)
}

const AGAIN_DAYS: [i64; 4] = [7, 14, 28, 90];

/// Setting holding until when each provider is paused by its request limit, as ISO times.
pub(super) const PAUSES: &str = "source_pauses";

pub(super) const PROVIDERS: [&str; 2] = ["FLUFFLE", "SAUCENAO"];

/// Whether run `r` counts: one that only hit a request limit or could not reach the provider does
/// not, so a file searched while offline keeps its place. `?4` is [`limits`].
pub(super) const COUNTS: &str =
    "r.imported=0 AND r.status NOT IN ('RUNNING','PENDING') AND coalesce(r.error,'') NOT IN (SELECT value FROM json_each(?4))";

/// Whether file `f` already has tags from a target site. `?2` is [`automatic_targets`].
pub(super) const FOUND: &str = "EXISTS(SELECT 1 FROM file_tags ft WHERE ft.file_id=f.id AND lower(ft.source) IN (SELECT lower(value) FROM json_each(?2)) AND ft.source_url IS NOT NULL)";

const ISO: &str = "'%Y-%m-%dT%H:%M:%fZ'";

/// Whether `provider` has no counted search of the file yet.
pub(super) fn never_searched(c: &rusqlite::Connection, id: &str, provider: &str) -> Result<bool> {
    Ok(c.query_row(
        &format!("SELECT NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=?1 AND r.provider=?2 AND {COUNTS})"),
        rusqlite::params![id, provider, "", limits()],
        |r| r.get(0),
    )?)
}

pub(super) fn limits() -> String {
    json!([
        source_remote::REQUEST_LIMIT,
        source_remote::SAUCE_DAILY_LIMIT,
        source_remote::SAUCE_SHORT_LIMIT,
        source_remote::UNREACHABLE,
        source_remote::OFFLINE
    ])
    .to_string()
}

/// Keep the latest result, the first counted attempt and enough recent attempts per provider
/// to tell when the last retry ran, even if the other provider keeps hitting its quota.
pub(crate) fn trim_history(c: &rusqlite::Connection, file: &str, run: &str) -> Result<()> {
    let params = rusqlite::params![file, run, AGAIN_DAYS.len() as i64, limits()];
    c.execute(
        &format!(
            "DELETE FROM source_retries WHERE file_id=?1 AND provider IN (
            SELECT r.provider FROM provider_runs r WHERE r.id=?2 AND {COUNTS})"
        ),
        params,
    )?;
    c.execute(&format!(
        "DELETE FROM provider_runs WHERE file_id=?1 AND id NOT IN (
           SELECT id FROM (
             SELECT id,status,created_at,counted,
               row_number() OVER (PARTITION BY provider,status ORDER BY created_at DESC,id DESC) AS latest,
               row_number() OVER (PARTITION BY provider,counted ORDER BY created_at DESC,id DESC) AS recent,
               row_number() OVER (PARTITION BY provider,counted ORDER BY created_at,id) AS first
             FROM (SELECT id,provider,status,created_at,({COUNTS}) AS counted FROM provider_runs r WHERE file_id=?1)
           ) ORDER BY (id=?2 OR (status='COMPLETED' AND latest=1) OR
                       (counted AND (first=1 OR recent<=?3))) DESC,created_at DESC,id DESC LIMIT 64
         )"
    ), params)?;
    Ok(())
}

/// The files on this device without a target source, each with `provider`'s next search, as
/// columns `id`, `created`, `last` (its latest search), `phase` (0 in the first week, 1 when
/// searched again) and `at` (`NULL` while SauceNAO waits for a Fluffle search or has no key, or when the provider is done).
/// `filter` narrows the files. Parameters: `?1` owner, `?2` targets, `?3` [`ready`], `?4` [`limits`].
pub(super) fn queue(provider: &str, filter: &str) -> String {
    debug_assert!(PROVIDERS.contains(&provider));
    let runs = |pick: &str| {
        format!("(SELECT {pick}(+r.created_at) FROM provider_runs r WHERE r.file_id=f.id AND r.provider='{provider}' AND {COUNTS})")
    };
    let (first, last) = (runs("min"), runs("max"));
    // A file searches daily for a week from its first search, then after `AGAIN_DAYS`.
    let in_week = format!(
        "(q.last IS NULL OR (q.first>strftime({ISO},'now','-7 days')
        AND strftime({ISO},q.last,'+1 day')<=strftime({ISO},q.first,'+7 days')))"
    );
    let later = format!("(SELECT count(*) FROM provider_runs r WHERE r.file_id=q.id AND r.provider='{provider}' AND {COUNTS}
        AND +r.created_at>strftime({ISO},q.first,'+7 days'))");
    let [a, b, c, d] = AGAIN_DAYS;
    let next = format!(
        "CASE WHEN q.last IS NULL THEN '' WHEN {in_week} THEN strftime({ISO},q.last,'+1 day')
            ELSE strftime({ISO},q.last,'+'||CASE {later} WHEN 0 THEN {a} WHEN 1 THEN {b} WHEN 2 THEN {c} WHEN 3 THEN {d} END||' days') END"
    );
    // SauceNAO waits for a Fluffle search, so its quota goes to files Fluffle could not match.
    let waits = if provider == "SAUCENAO" {
        "NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=q.id AND r.provider='FLUFFLE' AND {COUNTS})"
            .replace("{COUNTS}", COUNTS)
    } else {
        "0".into()
    };
    format!(
        "SELECT q.id,q.created,q.last,CASE WHEN {in_week} THEN 0 ELSE 1 END AS phase,
            retry.requested_at IS NOT NULL AS manual,
            CASE WHEN {waits} THEN NULL ELSE max(coalesce(retry.requested_at,{next}),json_extract(?3,'$.{provider}')) END AS at
        FROM (SELECT f.id,f.created_at AS created,{first} AS first,{last} AS last
            FROM files f JOIN library_folders folders ON folders.id=f.folder_id
            WHERE folders.user_id=?1 AND f.location_type='LOCAL' AND NOT {FOUND} {filter} LIMIT -1) q
        LEFT JOIN source_retries retry ON retry.file_id=q.id AND retry.provider='{provider}' AND retry.requested_at>q.last"
    )
}

/// New files first, newest first, then the files searched again, longest waiting first.
const ORDER: &str = "ORDER BY phase,CASE WHEN phase=0 THEN created END DESC,last,id";

/// The files `provider` searches now, in order; only first-week ones when `new_only`.
pub(super) fn due_files(
    c: &rusqlite::Connection,
    provider: &str,
    ready: &str,
    new_only: bool,
    limit: i64,
) -> Result<Vec<String>> {
    let (enabled, targets) = automatic_targets(c)?;
    if targets == json!([]) {
        return Ok(Vec::new());
    }
    let filter = if enabled {
        ""
    } else {
        "AND f.id IN (SELECT file_id FROM source_retries)"
    };
    let phase = if new_only { "AND phase=0" } else { "" };
    let mut query = c.prepare(&format!(
        "SELECT id FROM ({}) WHERE at<=strftime({ISO},'now') AND (?6 OR manual) {phase} {ORDER} LIMIT ?5",
        queue(provider, filter)
    ))?;
    let ids = query
        .query_map(
            rusqlite::params![
                OWNER_ID,
                targets.to_string(),
                ready,
                limits(),
                limit,
                enabled
            ],
            |r| r.get(0),
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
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
    PROVIDERS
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

/// Stops automatic searches with `provider` for `wait`, also across a restart.
pub(super) async fn pause(db: &Database, provider: &str, wait: Duration) {
    eprintln!(
        "Automatic {provider} searches paused for {} seconds.",
        wait.as_secs()
    );
    db.sources
        .paused()
        .insert(provider.to_owned(), tokio::time::Instant::now() + wait);
    let (provider, until) = (provider.to_owned(), iso_millis(SystemTime::now() + wait));
    let saved = db
        .call(move |c| {
            let mut pauses = read_setting(c, PAUSES, &json!({}))?;
            if !pauses.is_object() {
                pauses = json!({});
            }
            pauses[provider] = json!(until);
            write_setting(c, PAUSES, &pauses)
        })
        .await;
    if let Err(error) = saved {
        eprintln!(
            "[developer] An image search pause could not be saved, so a restart ends it: {error}"
        );
    }
}

/// Puts back the pauses saved by [`pause`] that still hold.
pub(super) async fn restore_pauses(db: &Database) {
    let saved = db
        .background_read(|c| read_setting(c, PAUSES, &json!({})))
        .await
        .unwrap_or_else(|error| {
            eprintln!("[developer] The saved image search pauses could not be read: {error}");
            json!({})
        });
    let (now, clock) = (tokio::time::Instant::now(), SystemTime::now());
    let mut paused = db.sources.paused();
    paused.clear();
    for provider in PROVIDERS {
        let until = saved[provider]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(SystemTime::from);
        if let Some(wait) = until.and_then(|until| until.duration_since(clock).ok()) {
            paused.insert(provider.to_owned(), now + wait);
        }
    }
}

/// What automatic search does next with a file: `{"state":"scheduled","at":…}`, or a `state` of
/// `running`, `off`, `stopped` (retry limit), `found` or `away` (the original is on another device).
/// With `ahead`, a file due now also gets `ahead`, the files its next provider searches first.
/// `Null` when the file is not in the library.
pub(crate) fn next_search(
    c: &rusqlite::Connection,
    id: &str,
    ready: &str,
    ahead: bool,
) -> Result<Value> {
    let (enabled, targets) = automatic_targets(c)?;
    let row = c
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=f.id AND r.status IN ('RUNNING','PENDING')),
                {FOUND},f.location_type='LOCAL'
                FROM files f JOIN library_folders folders ON folders.id=f.folder_id WHERE f.id=?5 AND folders.user_id=?1"),
            rusqlite::params![OWNER_ID, targets.to_string(), ready, limits(), id],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?)),
        )
        .optional()?;
    let Some((running, found, here)) = row else {
        return Ok(Value::Null);
    };
    if running {
        return Ok(json!({"state":"running"}));
    }
    if targets == json!([]) {
        return Ok(json!({"state":"off"}));
    }
    if found {
        return Ok(json!({"state":"found"}));
    }
    if !here {
        return Ok(json!({"state":"away"}));
    }
    let mut next: Option<(String, &str)> = None;
    let mut paused = false;
    for provider in PROVIDERS {
        let at = c
            .query_row(
                &format!("SELECT at,manual FROM ({})", queue(provider, "AND f.id=?5")),
                rusqlite::params![OWNER_ID, targets.to_string(), ready, limits(), id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?;
        if let Some((Some(at), manual)) = at {
            if !enabled && !manual {
                paused = true;
                continue;
            }
            if next.as_ref().is_none_or(|(soonest, _)| at < *soonest) {
                next = Some((at, provider));
            }
        }
    }
    let Some((at, provider)) = next else {
        return Ok(json!({"state":if paused {"off"} else {"stopped"}}));
    };
    let mut answer = json!({"state":"scheduled","at":at});
    if ahead && at.as_str() <= iso_millis(SystemTime::now()).as_str() {
        let queued = due_files(c, provider, ready, false, -1)?;
        if let Some(place) = queued.iter().position(|queued| queued == id) {
            answer["ahead"] = json!(place);
        }
    }
    Ok(answer)
}

fn file_schedule() -> String {
    format!(
        "SELECT id, min(at) AS next_at, max(manual AND at IS NOT NULL) AS manual,
         NOT EXISTS(SELECT 1 FROM provider_runs r WHERE r.file_id=scheduled.id AND r.status IN ('RUNNING','PENDING')) AS idle
         FROM ({} UNION ALL {}) scheduled GROUP BY id",
        queue("FLUFFLE", ""),
        queue("SAUCENAO", "")
    )
}

pub(crate) async fn retry_stopped(db: &Database, ready: String) -> Result<()> {
    let writer = db.clone();
    db.background_read(move |c| {
        let (_, targets) = automatic_targets(c)?;
        if targets == json!([]) {
            return Ok(());
        }
        // Materialize the expensive schedule before locking the writer. SQLite can spill
        // the candidates to disk, and the request time predates any intervening search.
        c.execute(&format!(
            "CREATE TEMP TABLE retry_candidates AS
             SELECT f.id,f.sha256,strftime({ISO},'now') AS requested FROM ({}) s JOIN files f ON f.id=s.id
             WHERE s.next_at IS NULL AND s.idle",file_schedule()),
             rusqlite::params![OWNER_ID, targets.to_string(), ready, limits()])?;
        writer.call_blocking(|main| {
            let tx = main.transaction()?;
            let mut candidates = c.prepare("SELECT id,sha256,requested FROM retry_candidates")?;
            let mut rows = candidates.query([])?;
            let mut insert = tx.prepare("INSERT INTO source_retries(file_id,provider,requested_at)
                SELECT f.id,p.key,?3 FROM files f CROSS JOIN json_each(?4) p WHERE f.id=?1 AND f.sha256=?2
                ON CONFLICT(file_id,provider) DO UPDATE SET requested_at=max(requested_at,excluded.requested_at)")?;
            while let Some(row) = rows.next()? {
                insert.execute(rusqlite::params![row.get::<_,String>(0)?, row.get::<_,String>(1)?, row.get::<_,String>(2)?, ready])?;
            }
            drop(insert);
            tx.commit()?;
            Ok(())
        })?;
        c.execute("DROP TABLE temp.retry_candidates", [])?;
        Ok(())
    }).await
}

pub(crate) fn progress(c: &rusqlite::Connection, ready: &str) -> Result<Value> {
    let (enabled, targets) = automatic_targets(c)?;
    let total: i64 = c.query_row(
        "SELECT count(*) FROM files f JOIN library_folders folders ON folders.id=f.folder_id
        WHERE folders.user_id=?1 AND f.location_type='LOCAL'",
        [OWNER_ID],
        |r| r.get(0),
    )?;
    let (unmatched, failed, queued) = if targets == json!([]) {
        (total, 0, 0)
    } else {
        c.query_row(
            &format!(
                "SELECT count(*), count(*) FILTER (WHERE next_at IS NULL AND idle),
                count(*) FILTER (WHERE idle AND (?5 OR manual) AND next_at<=strftime({ISO},'now'))
                FROM ({})",
                file_schedule()
            ),
            rusqlite::params![OWNER_ID, targets.to_string(), ready, limits(), enabled],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )?
    };
    Ok(
        json!({"total":total,"matched":total-unmatched,"pending":unmatched-failed,"failed":failed,"queued":queued}),
    )
}
