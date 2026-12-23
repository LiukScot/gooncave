# Handoff: GitHub username changed to lu-scot

On 2026-12-23 the owner's GitHub username changed from `LiukScot` to `lu-scot`.
Delete this file in the change that completes the last step.

## What broke

- GitHub Pages does not redirect. `https://liukscot.github.io/gooncave/` answers
  404; the site is now `https://lu-scot.github.io/gooncave/`.
- Linux copies installed up to 2.11.0 update from the old address, so they no
  longer receive updates. The `.flatpak` attached to 2.11.0 has the same
  problem.
- Links and API requests to `github.com/LiukScot/gooncave` still work through
  GitHub's redirect. The daily check for a newer version is one of them, so
  installed copies still show the dot on the menu when a release comes out.

## Steps

1. Merge the pull request that replaces the old name on `main`, then merge
   `main` into this branch.
2. In this branch, replace the old name in
   `frontend/src/features/settings/SyncSettings.tsx` (`RELEASES`). That line
   does not exist on `main`. Check with `git grep -i liukscot`.
3. Build a new release. The workflows take the address from the repository
   owner, so the new `.flatpak` and the published repository get the right one.
4. Put the notice below at the top of the release notes.
5. After the owner publishes, check that
   `https://lu-scot.github.io/gooncave/gooncave.flatpakrepo` contains the new
   address.

## Notice for the release notes

> **Linux: install this version by hand, once.** GoonCave's update address
> changed, so version 2.11.0 and earlier can no longer update from the software
> center. Download `GoonCave-linux-x86_64.flatpak` below and open it. Your
> library and settings stay, and later updates arrive by themselves again.

Installing the new file over the old copy replaces the update address. This was
checked with Flatpak 1.18.6 and small unsigned test packages, both for a copy
installed from a file and for one installed from the repository. It was not
checked with GoonCave's signed file or through a software center: try it on the
draft before publishing.

To change the address without downloading the file, find the remote's name with
`flatpak remotes -d`, then run:

```bash
flatpak remote-modify --user --url=https://lu-scot.github.io/gooncave/repo/ <remote>
```

Leave out `--user` for a system-wide install.
