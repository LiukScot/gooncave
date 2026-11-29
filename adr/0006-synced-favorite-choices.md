# ADR 0006: Favorite Choices Synced Between Devices

## Status

Accepted on 2026-11-30. Replaces the device-only rows of #599.

## Date

2026-11-30

## Context

1. #599 added `declined_favorites`, so that "Favorite every matched copy" and
   Auto-favorite source matches do not add back a post the person removed.
   Adding the favorite in GoonCave deleted its row. The rows stayed on one
   device, so another device could still add the post back.
2. #736 made the duplicate policy respect these rows too. The policy setting
   already syncs, so the policy can run on a device that never saw the removal.
3. When the file of a removed favorite cannot be deleted, its
   `favorite_items` row has to stay, because a retry finds the file through
   it. The policy took that row for a favorite made again on the site.
4. SQLite's update hook tells the sync which tables changed. It does not
   report tables declared `WITHOUT ROWID`, like `declined_favorites`.

## Decision

- **One row per choice.** `favorite_choices` stores `removed`, `refavorited`
  or `favorite` for a post, with the time of the choice. A favorite made in
  GoonCave also writes a row.
- **The time of the choice decides.** It is also the change time of the sync
  record, where other records use the time of the sync or import. A choice
  made later on the same device always gets a later time, even after one from
  a device whose clock is ahead.
- **`refavorited` is set by the favorites sync**, when a site lists a removed
  post on a page requested after the removal. The duplicate policy may use
  it; automatic favoriting still skips it.
- **A file waiting to be deleted stays out of the duplicate policy.** If it
  replaced its copies, a retry would delete the only one left.
- **The old table stays unused.** The migration copies its rows. A later
  release can drop it.

## Consequences

- Each post favorited or removed in GoonCave has a small row and a small sync
  record.
- The sync format does not change. Older versions keep the new records
  without applying them, so they do not follow these choices until updated.
- A backup does not replace a later favorite choice, unlike other records.
- The order of choices made on different devices depends on their clocks.
- A favorite made again on a site counts as removed until a favorites sync
  lists it.

## Rejected alternatives

- **Sync `declined_favorites` with deletion markers:** a device that adds a
  favorite without having the removal has no row to delete. It leaves no
  marker, so an older removal could win.
- **Use the time of the sync as the change time:** an old choice from a
  device that was offline would replace a later one until the device that
  made the later one synced again.
- **Compare the creation time of the favorite link with the removal:** a link
  kept for a retry keeps its old creation time after the post is favorited
  again. The migration uses this comparison once, as no better data exists.
- **Mark the link in the `favorite` record:** older versions drop fields they
  do not know when they share the record again.

## Before changing this

Deleting the row when a favorite is added, or using the time of the sync,
brings back conflicts where an older choice wins. Treating any link as a
favorite lets the policy add back a removed post or keep only a file that a
retry deletes.
