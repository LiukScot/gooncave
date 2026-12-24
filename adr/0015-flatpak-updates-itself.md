# ADR 0015: The Flatpak Installs Its Own Updates Through the Portal

## Status

Accepted on 2026-12-24. Builds on the Flatpak of
[ADR 0004](0004-flatpak-desktop-and-device-sync.md).

## Date

2026-12-24

## Context

1. The app said that a new version was out only with a dot on the menu and a row
   in Settings, and sent Linux users to their software center.
2. A Flatpak cannot replace its own files, and the manifest gives no access to
   the host's `flatpak` command.
3. The Flatpak portal (`org.freedesktop.portal.Flatpak`) installs an update for
   the app that asks. Every sandbox may talk to it.

## Decision

- **The core process asks the portal**, with `zbus`, through the `Updater`
  trait that the desktop shell registers. The iPhone app registers none, so its
  notice opens the releases page.
- **GitHub decides when the notice shows**, on both platforms. The portal's own
  `UpdateAvailable` signal is not used: it would add a check every 30 minutes
  and does not know the release notes.
- **The update starts only when the person clicks Update.** The system asks them
  to allow it the first time.
- **A new sandbox opens the new version.** A running sandbox keeps the version
  it started with, so the window ends with exit code 75 and
  `desktop/flatpak/gooncave.sh` runs `flatpak-spawn --latest-version`.

## Alternatives rejected

- **`flatpak-spawn --host flatpak update`** needs
  `--talk-name=org.freedesktop.Flatpak`, which lets the app run any command
  outside its sandbox.
- **Downloading the `.flatpak` file and opening it** fetches the whole app, where
  the repository sends only the changed files, and leaves the install to the
  software center.
- **`app.relaunch()` of Electron** starts again inside the same sandbox, in the
  old version.

## Consequences

- The portal refuses an update that needs more permissions than the installed
  version. A release that adds one to `finish-args` must say in its notes to
  update from the software center or with `flatpak update`; the app shows
  "The update did not install" with the releases page.
- The launcher script stays running beside the app, because it waits for the
  exit code. After a restart, the old sandbox stays open with only
  `flatpak-spawn` in it until the app closes.
