# GoonCave 3.0 launch checklist

[Android #688](https://github.com/lu-scot/gooncave/issues/688) and
[Windows #683](https://github.com/lu-scot/gooncave/issues/683) target the
same 3.0.0 release as Linux and iPhone. The [current workflow](versioning.md)
builds only Linux and iPhone. The choices marked proposed need owner approval.

## 1. Android distribution and content controls

Target the same providers and features on Google Play and GitHub. Test both
packages against the same cases. Revisit parity only if a specific policy
conflict or review finding requires a product decision.

### What comparable clients do

- **[e1547](https://play.google.com/store/apps/details?id=net.e1547)** advertises e621 and e926. Its [default identity](https://github.com/clynamic/e1547/blob/40d1bec6b058cac6ca75ffa467587b82b0883287/lib/client/data/factory.dart#L19-L40) uses e926 and applies a denylist to both sites. The [account form](https://github.com/clynamic/e1547/blob/40d1bec6b058cac6ca75ffa467587b82b0883287/lib/identity/widget/form.dart#L124) lets users enter a host when adding an account.
- **[The Wolf’s Stash](https://zepiwolf.se/tws/)** offers Play and direct APK downloads. Its [terms, section 3.7](https://zepiwolf.se/tws/terms-of-service/) require users to meet the adult age condition to disable safe mode. The terms do not establish how the app verifies age.
- **[Boorusama](https://play.google.com/store/apps/details?id=com.degenk.boorusama)** lists e621ng. Its [search code](https://github.com/khoadng/Boorusama/blob/d8f73cdf9f02cd623f0f6561bde783843f42b906/lib/core/search/queries/tag_query_composer.dart#L49-L80) can request only safe posts or exclude explicit posts. Those choices differ when a site also has a questionable rating. An optional [cover](https://github.com/khoadng/Boorusama/blob/d8f73cdf9f02cd623f0f6561bde783843f42b906/lib/core/posts/post/src/widgets/explicit_block_overlay.dart#L38-L88) lets users reveal an explicit thumbnail. The [rating filter](https://github.com/khoadng/Boorusama/blob/d8f73cdf9f02cd623f0f6561bde783843f42b906/lib/core/configs/config/src/types/booru_config_rating_filter.dart) and [blur setting](https://github.com/khoadng/Boorusama/blob/d8f73cdf9f02cd623f0f6561bde783843f42b906/lib/core/posts/post/src/types/media_blur_condition.dart) both define their default as `none`.

These sources document public code and publisher statements. They do not
establish installed Play defaults, identical APK behavior or Google's review rationale.

### First Play submission and GitHub APK

Keep the existing Accounts flow for both channels. Do not preselect e926,
add a separate Play edition or introduce a new content switch for the first
submission. Record any concrete review finding before changing this scope.

- [ ] Verify on a clean install that no provider content appears before setup. Open Accounts → Add site → choose e621 or Rule34 → confirm Add. Check that backing out before confirmation leaves the site inactive.
- [ ] Repeat with a custom address and check Explore, suggestions, thumbnails, deep links and subscriptions before and after activation.
- [ ] Test an existing library on a second device. Sync transfers the enabled flag, so record what appears without local activation after sync, backup restore and offline restart. Include this path in reviewer instructions.
- [ ] Document actual age screening, filtering, reporting, blocking and moderation. Multiple steps to add a provider alone do not establish that Google treats it as a content filter. Disclose any gaps and resolve applicable requirements before submission.
- [ ] Review recommendations, listing assets and reviewer access against [Google’s incidental content rules](https://support.google.com/googleplay/android-developer/answer/12923286?hl=en). Content must remain primarily non-sexual and the app must not promote sexual content. Record results for each channel before submission.

## 2. Start account and signing work early

- [ ] Verify the Play Console account, contact details and [package registration](https://developer.android.com/developer-verification/guides/google-play-console) for both distribution paths. Check the countries targeted by the APK.
- [ ] Check [production access](https://support.google.com/googleplay/android-developer/answer/14151465). For personal accounts created after 13 November 2023, keep at least 12 testers continuously opted in for 14 days in a closed test, then apply. Allow additional time for review.
- [ ] Reserve the final application ID before uploading. For interchangeable builds, supply an owner-controlled app signing key to [Play App Signing](https://developer.android.com/studio/publish/app-signing) and sign the GitHub APK with that key. Use a separate upload key for the Android App Bundle (AAB) that Google processes into APKs.
- [ ] Back up keys securely, document recovery access and restrict signing to protected release jobs. Compare the installed Play certificate with the GitHub APK certificate. Register the shipping fingerprint for Android OAuth.
- [ ] Prepare a public privacy policy, in-app policy link, Data safety form, content rating, target audience, ads declaration, support contact, screenshots and review instructions. Trace provider logins, Drive, WebDAV, optional Cloudflare activity and diagnostics against actual network traffic.

## 3. Prove the Android app on devices

Proposed starting point: reuse the [iPhone shell pattern](../ios/README.md)
with Tauri, React and the local Rust core. Prototype the Android bridge before
committing to it. Swift integrations need Android equivalents.

- [ ] Choose the oldest supported Android version and CPU architectures after checking device coverage and native dependencies. Check the [target API requirement](https://developer.android.com/google/play/requirements/target-sdk) at submission. Verify [16 KB page support](https://developer.android.com/guide/practices/page-sizes) for every native library.
- [ ] Build with a pinned JDK, Gradle wrapper, Android SDK, NDK and Rust targets on a clean runner. Produce a signed installable APK and a signed AAB. Test the Play-generated install separately.
- [ ] Validate private SQLite and library storage, system file pickers, persisted folder access, sharing, secure token storage, browser login return and revocation. Test denied permissions and full storage.
- [ ] Exercise gallery scrolling, back navigation, playback, thumbnails, tagging and search on a real phone. Interrupt imports and sync by locking the phone and killing the process. Verify restart offline without duplicates or lost favorites.
- [ ] Test Drive and WebDAV with an existing desktop library, including conflicts, deleted files and backup restore. Record exceptions against the [feature inventory](feature-inventory.md) before promising parity.

## 4. Prove the Windows installer

Proposed first target: a per-user Windows 11 x64 installer on GitHub.
Reuse the current Electron window and Rust desktop process to limit changes.
The early Tauri proposal in ADR 0004 predates the [current desktop build](development.md).
Confirm the OS range, installer format and publisher before packaging.

- [ ] Build on a clean Windows runner. Package the frontend, Electron, Rust executable, FFmpeg and ffprobe with required runtimes and redistribution notices. Decide whether to ship tagging after validating a Windows runtime against [core support](core.md).
- [ ] Choose a [Windows signing service or certificate](https://learn.microsoft.com/windows/apps/package-and-deploy/code-signing-options). Sign and timestamp the executables and installer. Verify publisher and signature on a clean machine. Record SmartScreen behavior.
- [ ] Install as a standard user without developer tools. Check paths with spaces and Unicode, locked files, provider login, playback, sync, application exit and process cleanup.
- [ ] Route updates to the Windows installer. Test an upgrade over a signed candidate, a failed install and uninstall. Verify the library survives and document how to remove remaining data.

## 5. Rehearse one release

| Destination | Proposed new output | Acceptance check |
| --- | --- | --- |
| Play Console | Private AAB | Install through a test track and verify production access |
| GitHub draft | `GoonCave-android.apk` | Verify signature and install directly on a clean phone |
| GitHub draft | `GoonCave-windows-x64.exe` | Verify signature and upgrade on a clean Windows profile |

- [ ] Extend change detection in `.github/scripts/release-prs.sh` and CI for new app paths. Test an Android-only change. Require the existing [suites](testing.md) and platform-specific build, install and smoke checks.
- [ ] Extend `.github/workflows/weekly-release.yml` to build all four platforms from one commit. Use the explicit 3.0.0 override only for launch. Verify Settings → Report issue on every device. Keep database, backup and sync versions independent.
- [ ] Allocate increasing Android version codes across tracks and retries. For a shared identity, test Play → newer APK and APK → newer Play builds without uninstalling. Check local files, logins and sync state after each upgrade.
- [ ] Route Play users to Play when their update is available. Keep GitHub APK and Windows downloads on GitHub. Verify Linux Flatpak updates and iPhone installation still work.
- [ ] Block the draft on any missing or invalid package. Attach only the existing IPA and Flatpak plus the APK and installer. Retain the AAB privately. Record the commit, version codes, signatures, test results and Play review status.
- [ ] Coordinate store review with owner publication. If Play is delayed, obtain an explicit launch decision. Keep the GitHub release in draft until the owner publishes it.
- [ ] Verify public downloads and the Play listing. If a defect ships, halt any active staged rollout, preserve user data and prepare a higher-version fix from a new shared commit.
