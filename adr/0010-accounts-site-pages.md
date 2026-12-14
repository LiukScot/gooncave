# ADR 0010: Accounts Lists Sites and Gives Each Its Page

## Status

Accepted on 2026-12-14, for #604.

## Context

1. Accounts showed every site expanded: three switches, the credential fields
   and four buttons each, then a table of nine engines by ten features.
2. "Signed in as" meant only that a session cookie was saved. Test ran one
   search and copied its error onto the session cookie line, so a sign-in was
   never checked when the search failed.
3. Rule34 without an API key answers "Missing authentication", which the core
   reported as "unexpected post list. Check its engine in Accounts".

## Decision

- **A list, then a page per site.** Accounts lists the sites with chips for
  Read, Favorites and Login and the first problem in words. The site's page
  holds the three lines with the button that fixes each, the fields, the
  options, Re-fetch tags and Delete site.
- **Three checks, apart.** `POST /booru-sites/{id}/test` returns `read`,
  `favorites` and `login`. The sign-in is checked even when the search fails.
- **What needs no request is known at once.** Each site carries `access`,
  computed from its saved credentials, so a missing key shows without asking
  the site. `booru_favorites::missing` is the one place that decides what
  favorites lack.
- **The last answer is kept, and normal use keeps it fresh.** The table
  `site_access` holds, per site, what the site last answered about read,
  favorites and login. Explore searches update read; adding or removing a
  favorite, and a favorites sync the site refuses, update favorites; a site
  page's check updates all three. Only answers of the site count: a lost
  connection, an outage or a pause it asks for changes nothing. Saving the
  address, engine or credentials forgets the answers, which were about the old
  ones. A credential known to be missing wins over a kept answer.
  `access::record` is the one place that decides what an answer means. The
  table stays on the device: it is not synced or backed up.
- **One check when a site's page opens**, which also updates the list.
- **One check for a site the core has no answer from**, when Accounts lists it:
  a site just added, or one whose address or credentials changed. It runs once
  while the app runs, so a site that cannot be reached is not asked on every visit.
- **The feature table goes.** Each suggested site names what it adds to
  every site (favorites, tag search, hot, popular, vote, relations, pools).
- **Adding asks for no credentials.** Add site has its own page: type any
  address in the field at the top or pick a suggested site, confirm, and the
  site's page opens, where the credentials and their checks are. The field
  finds the engine as the address is typed and lets the person pick it when it is not recognized.
- **Sites are listed A to Z.** The manual order and `POST /booru-sites/reorder`
  go; Explore and source matching use the same name order, so no order is left
  that the person cannot see or change. `sort_order` stays in the database and
  in the sync format, unused, until a later release drops it.
- **A new site syncs and auto-favorites.** Automatic sync and Auto-favorite
  source matches start on; the owner asked for both.

## Alternatives rejected

- **Every site expanded as a checklist.** Every fix stays in view, but the page
  grows with each site, which is the problem the issue started from.
- **A guided setup per site.** Good the first time, slow for a site already set
  up.
- **Checking every site when Accounts opens.** It shows fresh states, but costs
  one to two requests per site on each visit.
- **Keeping the answer only until the app closes.** No table, but the list
  said "not checked" after every start, and the owner read it as broken.
- **Keeping the move arrows.** They keep the person's order in Explore, but
  add two controls to every row for a choice few people make.
- **Credentials in the add form.** One step fewer, but the form repeated the
  site page's fields without its checks or its fixes.

## Consequences

- A site that cannot be reached when Accounts first lists it stays "not
  checked" until the next start, until it is used or until its page is opened.
- Searches outside Explore (subscription feeds, relations) and reading a
  favorites list that works do not update the state: the first reads through
  other paths, the second does not prove adding favorites works.
- An order set with the old arrows is lost: Explore shows the sites A to Z.
- The engine table no longer lists features every engine has (tags, source
  matching, newest posts).
