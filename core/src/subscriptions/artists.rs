//! Keeping followed artists and site watchlists in step.

use super::*;

/// Follow changes refused in a row before one account's sync stops for this round.
pub(super) const MAX_FOLLOW_FAILURES: usize = 3;
/// Settings unfollows one artist and syncs at once, so more than this many removals in one sync
/// means the local list was lost or emptied (a restored backup, a sync gone wrong), not chosen.
pub(super) const MAX_UNWATCH_AT_ONCE: usize = 3;
/// Two-way sync of the artists with each enabled FurAffinity watchlist (see `store::reconcile`).
/// A failed account is returned as an error and retried on the next sync; its changes are kept.
/// The caller holds the `subscriptions` lock.
pub(crate) async fn sync_artists(
    db: &Database,
    t: &Transport,
    sites: &[Site],
) -> Result<Vec<Value>> {
    let mut errors = Vec::new();
    for site in sites
        .iter()
        .filter(|s| s.enabled && s.engine == "furaffinity")
    {
        let failed =
            |e: &Error| json!({"siteId":site.id,"siteName":site.name,"error":e.to_string()});
        let watched = match remote::artists(t, site).await {
            Ok(names) => names.iter().map(|n| n.to_lowercase()).collect::<Vec<_>>(),
            Err(e) => {
                errors.push(failed(&e));
                continue;
            }
        };
        let id = site.id.clone();
        let (seen, local) = db
            .call(move |c| Ok((store::seen_artists(c, &id)?, store::artists(c)?)))
            .await?;
        let mut plan = store::reconcile(&watched, seen.as_deref(), &local);
        if plan.unwatch.len() > MAX_UNWATCH_AT_ONCE {
            eprintln!(
                "[developer] The artist list lost {} FurAffinity artists at once; they are imported again instead of unwatched",
                plan.unwatch.len()
            );
            errors.push(failed(&Error::Invalid(format!(
                "{} artists left the list at once, so they were added back instead of unwatched on FurAffinity. Unfollow them one at a time.",
                plan.unwatch.len()
            ))));
            // Only the lost artists come back: the rest of the plan stays, so an artist unwatched
            // on FurAffinity since the last sync is not watched again.
            plan.local.append(&mut plan.unwatch);
        }
        if plan.local.len() > store::MAX_ARTISTS {
            // Saving it would leave a list GoonCave refuses to read back.
            errors.push(failed(&Error::Invalid(format!(
                "Importing this watchlist would pass {} followed artists. Unfollow some, then reload.",
                store::MAX_ARTISTS
            ))));
            continue;
        }
        let mut now = watched;
        // `seen` with only this sync's own watches and unwatches, for a list changed meanwhile.
        let mut done = seen.unwrap_or_default();
        let mut missing = Vec::new();
        let mut failures_in_a_row = 0;
        for (artist, watch) in plan
            .watch
            .iter()
            .map(|a| (a, true))
            .chain(plan.unwatch.iter().map(|a| (a, false)))
        {
            if let Err(e) = remote::set_artist(t, site, artist, watch).await {
                // Not on FurAffinity: the name stays a search on the boorus and is no failure.
                if matches!(e, Error::Refused { code, .. } if code == USER_NOT_FOUND) {
                    if watch {
                        missing.push(artist.clone());
                    }
                    continue;
                }
                // One artist FurAffinity does not know must not hold back the others; a run of
                // refusals is an expired session, where every further request would fail too.
                errors.push(failed(&Error::Invalid(format!("{artist}: {e}"))));
                failures_in_a_row += 1;
                if failures_in_a_row == MAX_FOLLOW_FAILURES {
                    break;
                }
                continue;
            }
            failures_in_a_row = 0;
            if watch {
                now.push(artist.clone());
                done.push(artist.clone());
            } else {
                now.retain(|a| a != artist);
                done.retain(|a| a != artist);
            }
        }
        let id = site.id.clone();
        db.call(move |c| {
            let tx = c.transaction()?;
            // A follow or device sync may have changed the list during the requests above.
            // Saving would drop that change, and saving the whole watchlist would read its new
            // artists as removed here next time; the next sync starts from the new list. It still
            // needs what this sync changed on FurAffinity, or it reads that as changed there.
            if store::artists(&tx)? != local {
                store::save_seen_artists(&tx, &id, &done)?;
            } else {
                plan.local.retain(|a| !missing.contains(a));
                if plan.local != local {
                    store::save_artists(&tx, &plan.local)?;
                    if !missing.is_empty() {
                        eprintln!(
                            "[developer] {} followed artists are not on FurAffinity and are now searches",
                            missing.len()
                        );
                        let searches = store::searches(&tx)?;
                        let searches = searches.iter().chain(&missing).collect::<Vec<_>>();
                        write_setting(
                            &tx,
                            "subscriptions.tags",
                            &json!(store::normalize_searches(&json!(searches))?),
                        )?;
                    }
                }
                store::save_seen_artists(&tx, &id, &now)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    }
    Ok(errors)
}
