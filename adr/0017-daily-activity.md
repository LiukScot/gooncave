# Daily activity across installations

## Status

The dedicated Worker and EU D1 database are provisioned on a personal Cloudflare
account. The approved recovery window is seven days on Workers Free. Reassess
retention before changing plans.
Reuse the Worker source across apps with a separate deployment, database and
schedule per app. This keeps reports separate without sending an app identifier.

## Decision

Ask once per installation, including upgrades, with no default. Declining gives
the same access as accepting. Settings → Extra → Privacy changes this choice.
The local database stores the choice for all windows. Only a visible, unlocked app with consent can start a report. A day is UTC.
Neither sync, app updates, builds nor tests initiate reports.

A release sends the UTC day, one daily installation code and optionally one
daily group code to a Cloudflare Worker. Each code comes from a distinct random
UUID, its purpose and the day. Only the group seed travels through existing
sync. The Worker receives no seeds, folder identifiers, hardware identifiers,
provider details, searches or content. Cloudflare handles the source IP in
transit. The Worker never reads it, matches on it or logs request bodies.
Treat codes as pseudonymous while they can link reports on the same day.

D1 keeps one row per day and installation. Hourly at minute five UTC the
Worker saves totals for closed days and removes their reports in a single
batch. Reject new reports while an earlier day still has individual reports. Monitor scheduled failures to keep live retention under 48 hours.
[Time Travel](https://developers.cloudflare.com/d1/reference/time-travel/)
can recover deleted data for another seven days on Free or thirty on Paid.
Totals remain indefinitely. Withdrawal stops future reports on that device.
No identity lookup exists to retrieve an individual's past reports.

## Alternatives and limits

A mandatory account or QR pairing would add setup. Counting installations alone
would count a synced phone and desktop twice. A permanent server-side identifier
would allow tracking across days. A self-hosted backend needs ongoing operations.
The public ingestion endpoint cannot prove that a sender is an actual installation.
Use the report for adoption estimates only. Never use it for billing.
