# ADR 0012: Google Drive as a Sync Folder

## Status

Accepted on 2026-12-22. Completes the "later Google Drive" of
[ADR 0004](0004-flatpak-desktop-and-device-sync.md).

## Date

2026-12-22

## Context

1. A WebDAV folder needs a server or an account with a provider that offers
   one. Many people already have a Google account.
2. Google Drive has no paths, accepts several files with one name and has no
   conditional write: the `If-Match` that protects the WebDAV sync file does
   not exist there.
3. Google refuses sign-in pages inside an app's own web view.
4. Checked with a real account: with the `drive.file` scope,
   the iPhone client and the desktop client of one Google project see, read and
   delete each other's files. The desktop client needs a client secret, the
   iPhone client does not.

## Decision

- **One folder at a time.** Connecting one disconnects the other, in one
  transaction and only after the new one answered. A sync in progress stops for
  it: the first one with a large library takes minutes, and waiting for it made
  Disconnect look broken. Only a database write already started is waited for,
  so no record of the old folder is stored after the change.
- **Smallest access.** Only `drive.file`: files GoonCave made.
- **Found by a mark.** The folder carries the property `gooncave = sync`.
  If two devices made one at the same moment, both take the oldest.
- **Add, then delete.** A write adds a file, then deletes only the ids it had
  read. The set of ids is the version. A reader merges every version it finds
  and writes one that holds them all, so a lost race costs a merge, not data.
- **No path is an empty answer.** After an empty listing the core checks that
  the folder is not deleted. Otherwise a trashed folder would look empty and
  the files only it holds would leave the Gallery.
- **Sign-in.** OAuth with PKCE, in the browser with a `127.0.0.1` answer on the
  desktop and in `ASWebAuthenticationSession` on the iPhone.
- **Client secret.** Google does not treat it as confidential in an installed
  app. It still stays out of the repository: the build receives it from a
  GitHub secret.
- **Ask, do not listen.** The open app asks the folder every 2 minutes whether
  the sync file changed, with one small request. Before, a device read the
  folder only at its start, so an app left open never showed what another device
  did. On mobile data the iPhone asks every 10 minutes. Changes travel as small
  files ([ADR 0014](0014-sync-changes-as-small-files.md)).
- **Limits.** 5 minutes for the sign-in. A token is renewed 5 minutes before it
  ends. A busy Google is asked again after 1, 2 and 4 seconds, then by the
  sync's own retry every minute.
- **iPhone downloads in the background** start with a token that lasts an hour.
  A 401 puts the file back in the queue instead of marking it failed.

## Alternatives rejected

- **Both folders at once:** two places to merge, and no clear answer to which
  one holds an original.
- **The hidden `appDataFolder`:** the owner could not see or copy the library.
- **Full `drive` access:** Google requires a yearly paid security assessment,
  and GoonCave would be able to read every file.
- **Replace the file's content in place:** the later of two uploads would erase
  the changes of the first without a trace.
- **Drive's change notifications:** they need a public server to receive them,
  and WebDAV has none.
- **A lock file:** a device that stops while holding it blocks the others.
- **A trait for folders:** there are two, known at build time; an enum is
  shorter.

## Consequences

- A build without the secret cannot connect Google Drive on the desktop. The
  page says so and offers WebDAV.
- While the Google project is in testing, only listed test users can sign in,
  and access ends after 7 days. Publishing it needs a home page and a privacy
  policy.
- An upload stopped halfway starts again from the beginning.
