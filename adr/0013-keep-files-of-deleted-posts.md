# ADR 0013: A Booru Favorite Leaves the Device Only While Its Site Offers It

## Status

Accepted on 2026-12-22. Replaces the rule of #548 that a booru favorite always
has a copy on its booru.

## Context

1. With Keep every file on this device off, #548 frees booru favorites even
   when the sync folder has no copy. It protects devices short of space, such
   as an iPhone without a sync folder.
2. Sites delete posts: about 6 favorites in 1,000 were no longer on e621,
   Rule34, Danbooru or FurAffinity when their lists were read for this decision.
   Turning the option off deleted their only copy when the folder had none.
3. All four sites leave deleted posts out of the account's favorites list, or
   list them without a file. The full favorites sync reads that list 30
   seconds after start and once a day.

## Decision

- **The favorites list decides.** A full sync writes the saved favorites the
  site did not offer to `missing_favorites`, and the time of the reading to
  `favorite_listings`. A favorite new to the table is checked against a second
  reading, because posts move between pages while files download.
- **A favorite is freed only if** its site offered it in a full reading of the
  last 48 hours, or the sync folder holds the file. 48 hours let one daily
  sync fail.
- **A file downloaded moments ago needs no recent reading**: the site or the
  folder just gave it. Without this, the first sync of a phone would fill it.
- **One rule**, `on_booru` in `core/src/originals.rs`, serves the clean-up and
  the paths that free one file.
- **The tables stay on the device.** Each device reads the sites itself.

## Alternatives rejected

- **Free a favorite only with a copy in the folder.** Simple, but a device
  without a folder could free nothing.
- **Only warn when the option is turned off.** The files would still be lost.
- **Ask the site for each post before freeing it.** Thousands of requests for
  what one list already says.

## Consequences

- A second reading of a site's list runs when a favorite is missing for the
  first time. No other request is added.
- A favorite the person removed on the site also stays on the device: the list
  does not tell it from a deleted post.
- Favorites of a site turned off, without an account or without Automatic sync
  stay on the device after 48 hours, unless the folder has them.
- A file that left the device before its post was deleted cannot come back
  unless the folder has it.
