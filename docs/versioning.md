# Releases and issue planning

GoonCave uses one release version for every supported platform. Desktop and
iPhone run the shared Rust core without a server
([ADR 0004](../adr/0004-flatpak-desktop-and-device-sync.md)).

## Platforms

| Platform | Release file | Status |
| --- | --- | --- |
| Linux | `GoonCave-linux-x86_64.flatpak` | Updates through the [Flatpak repository](https://lu-scot.github.io/gooncave/) |
| iPhone | `GoonCave-iphone.ipa` | Unsigned IPA; the owner signs it with KravaSign |
| Android | Google Play and a signed GitHub APK | Planned for 3.0.0, pending Play review |
| Windows | Installer | Planned for 3.0.0 |

See the [3.0 launch checklist](release-3.0.md) before adding Android and
Windows to the workflow. The build steps below describe Linux and iPhone today.

Every release rebuilds all supported platforms from the same commit, even if
only one platform changed. Package filenames are stable and omit the version. The release and tag identify
the shared version; the iPhone bundle also receives it during the build. A platform's
feature coverage is tracked separately in its roadmap and the
[feature inventory](feature-inventory.md); the shared number does not certify
that every feature works on every platform.

## Version numbers and tags

Use `MAJOR.MINOR.PATCH` and one Git tag `v<version>`, such as `v1.3.0`.
The workflow creates that tag with the draft release. Do not edit release
numbers in source files or push release tags by hand.

- `MAJOR`: an explicit decision by the owner; never advanced automatically.
- `MINOR`: at least one shipped pull request has the `enhancement` label.
- `PATCH`: other shipped changes.

The `dependencies` label excludes a dependency-only pull request from automatic
release detection. Markdown-only changes also do not trigger a release.
The collector reads app paths in `core/`, `frontend/`, `desktop/` and `ios/`,
the Cargo manifests and lockfile, and the Rust toolchain configuration.
`.github/scripts/release-prs.sh <previous tag> <commit>` lists the matching
squash-merged pull requests once each, including their titles, bodies and labels.

The workflows give the core this version and its commit through the
`GOONCAVE_VERSION` and `GOONCAVE_COMMIT` build variables, shown on Settings →
Report issue. Other builds show `development` and `unknown`.

`GOONCAVE_GOOGLE_CLIENT_SECRET` gives the Linux build the secret of GoonCave's
Google client, from the `GOOGLE_CLIENT_SECRET` repository secret. A build
without it works, but offers only WebDAV, so a release stops when the secret is
missing; the iPhone needs none. See
[development](development.md) to use Google Drive in a local build.

Database migrations, sync and backup formats keep their own versions.

### Migration from platform versions

Historical `desktop/v*`, `ios/v*`, `android/v*` and `release/<date>` tags and
releases remain available. Do not rename or delete them.

When there is no unified tag, the workflow uses the highest legacy platform
version reachable from `main` as its baseline. It advances `MINOR` if the
subsequent shipped changes include an enhancement, otherwise `PATCH`. It
creates this first unified release even when there are no subsequent shipped
changes, so both platforms acquire the shared version. For example, a legacy
maximum of `1.2.1` becomes `1.2.2` without an enhancement, or `1.3.0` with one.
With no version tags at all, the first version is `1.0.0`.

Later runs compare against the highest `v<version>` tag reachable from `main`,
including drafts. With no shipped changes and no version override, there is
no release. An explicit version must be valid `MAJOR.MINOR.PATCH`, contain no
leading zeroes, exceed the baseline and have no existing `v<version>` tag.
Existing legacy drafts remain unchanged; review them separately before publishing.

## Building and publishing

The owner's scheduled agent starts `Weekly release` once a week. The owner
can also request a run:

```sh
gh workflow run weekly-release.yml --ref main
```

To choose one version for all platforms:

```sh
gh workflow run weekly-release.yml --ref main -f version=1.3.0
```

The workflow:

1. Chooses one version from merged changes or the explicit override.
2. Builds Flatpak and IPA from the workflow's `main` commit with that version.
3. Waits for both builds to succeed. It does not run the iPhone shell tests
   again: every pull request must pass them before it merges
   ([ADR 0011](../adr/0011-release-one-mac-runner.md)).
4. Signs the Flatpak and points it at the Flatpak repository
   (`.github/scripts/flatpak-bundle.sh`), so an install made from the file
   updates from that repository.
5. Creates a draft titled `GoonCave <version>`, tagged `v<version>`, with the
   IPA, the Flatpak and empty notes, then pushes the tag at that same commit.
   It never carries old binaries into a new release.

A build failure prevents the draft. No checksum or metadata files are attached.
The Flatpak commit records the shared version, and the iPhone bundle receives
it during its build; source package
versions remain development placeholders. CI builds use the same package
filenames inside run-specific artifacts and are not releases.

Once a day a release build asks GitHub for the latest published release. When
its tag is higher than the running version, a card says so: in the side menu of
a wide window, at the top of Library and Explore on a phone. What's new opens
the notes of that release, which are the text of the GitHub release. Closing the
card keeps it away on that device until a newer version; the dot on the menu and
the row at the top of Settings, which opens the same notes, stay. Drafts do not
count, and a build without `GOONCAVE_VERSION` never asks. When GitHub does not
answer, nothing shows and the app log says why.

On iPhone the notes link to the releases page. The Flatpak installs the update
itself through the Flatpak portal, shows the progress and offers Restart
([ADR 0015](../adr/0015-flatpak-updates-itself.md)). It updates from where it was
installed, so between publishing a release and the end of the `Flatpak
repository` workflow the installed version can lag behind GitHub. Restart
opens the version installed by Flatpak. The next launch compares that version
with GitHub again. If the portal has nothing to install, the app compares the
running and installed Flatpak commits so an update from the software center
also offers Restart. If the portal disconnects, the app offers another try.

The agent that started the run writes `**New**` and `**Fixed**` lists; omit
empty lists. Mention the platform when a change applies only there. Compare
with the previous release's code; PR descriptions and labels are only hints.
Describe each fix as the problem the user had. A bug introduced and fixed
between the two tags is not a release fix. Write for app users who have never
seen the code, without PR numbers or internal details. Reread each item before
reporting the draft ready, as [AGENTS.md](../AGENTS.md) describes.

Test the IPA and the Flatpak attached to the draft before publishing. Only the
owner publishes. Publishing starts the `Flatpak repository` workflow: it puts
the release's Flatpak into a signed Flatpak repository on GitHub Pages
(`https://lu-scot.github.io/gooncave/`), from which installed desktop copies
update. The repository holds only the latest published release. To publish it
again, run `gh workflow run flatpak-repo.yml --ref main`.

The same run publishes the home, support and privacy pages in `website/`.
Google requires the home page and privacy policy for Drive sign-in. A change goes
online with the next release or with that command. Update the policy, and its
date, in the change that sends new data anywhere or stores new data in Drive.

Settings → Donate opens `https://lu-scot.github.io/gooncave/support.html`
in the system browser on desktop and iPhone. The shared Settings menu has
no store-specific visibility filter. Publish the page before distributing
a build that links to it.

The Support page displays public SEPA details. Copy IBAN removes grouping
spaces. Without JavaScript the details stay visible for manual copying. When
changing the recipient or IBAN, regenerate `website/sepa.png` locally with
`qrencode -l M -s 10 -m 4 -o website/sepa.png`. Feed it the seven lines
`BCD`, `002`, `1`, `SCT`, an empty BIC, the recipient and the unspaced IBAN
in UTF-8 with LF separators and no final newline. Leave the amount to the
sender. Decode the rendered QR and compare both fields with the page before
publishing. The GitHub Sponsors button opens the maintainer’s public
[sponsorship page](https://github.com/sponsors/lu-scot) for one-time or
monthly contributions.

Both workflows need the `FLATPAK_GPG_PRIVATE_KEY` secret holding an
ASCII-armored signing key without a passphrase, and the repository workflow
needs GitHub Pages with the source set to GitHub Actions. The public half is
`desktop/flatpak/gooncave-repo.gpg`; each signed `.flatpak` file carries it,
and both workflows stop if the secret holds another key. Keep that key:
installed copies trust only it, and a new key makes them stop updating until
each user installs again. To replace it, export the new public key with
`gpg --export <fingerprint> > desktop/flatpak/gooncave-repo.gpg` in the same
change that updates the secret.

A copy first installed from a `.flatpak` file of 2.4.0 or earlier, which was
not signed, keeps signature checks off on its `desktop-origin` remote even after
a signed file is installed over it. A system-wide install then fails to update
with `Can't pull from untrusted non-gpg verified remote`. `flatpak remotes -d`
shows the remote with `no-gpg-verify`. Turn the checks back on with the
repository key:

```bash
curl -fL https://raw.githubusercontent.com/lu-scot/gooncave/main/desktop/flatpak/gooncave-repo.gpg -o /tmp/gooncave-repo.gpg && flatpak remote-modify --gpg-verify --gpg-import=/tmp/gooncave-repo.gpg desktop-origin && flatpak update app.gooncave.desktop
```

To reject a draft, the owner deletes the draft and its `v<version>`
tag together, so the next run does not skip those changes.

## Issues

The repository uses no GitHub milestones. Use `platform:desktop`,
`platform:ios` and `platform:android` labels for affected distributions.
Keep scope and acceptance criteria in the issue description. The
[iOS roadmap](../ios/README.md) owns iPhone capability planning.

## Parity

A platform reaches parity when every row of the
[feature inventory](feature-inventory.md) works on it. Platform restrictions
need a documented equivalent or an owner-approved exception.
