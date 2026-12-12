<div align="center">

# GoonCave

**Your favorites from every booru, in one place on your own devices.**

Local-first media library with a booru-style interface, dual-way favorites sync, and a real tag database.

<!-- screenshot: drop a gallery screenshot here -->
<!-- <img src="docs/screenshot.png" alt="GoonCave gallery view" width="800"> -->

</div>

---

## Why GoonCave

Your favorites are scattered across e621, Danbooru, Gelbooru and half a dozen other sites — each with its own account and its own tags. GoonCave pulls them onto your own disk and gives you one gallery, one search, one tag vocabulary.

## Features

### Library

- Local-first: files live on your disk, browsed through a booru-style gallery
- Duplicate check system
- Auto-tagging: a WD14 model labels your files, so even files without a source can have tags
- Parent/child posts: a file whose booru post has relatives is marked in the gallery, and the whole group shows as thumbnails in the detail view — in Explore too
- Pools: a post that belongs to a comic or a set gets a prev/next navigator in the detail view, and the pool opens as its own page-by-page view (e621 and Danbooru)

### Sync

- Add your own booru sites
- Dual-way favorites sync
- Tag fetch and source matching across every configured site
- Source finder: automatic scans via the Fluffle and SauceNAO APIs discover where your files came from
- Follow your favorite artists and get a feed composed of only their posts

### Search

- Booru syntax: `a b` requires both, `~a ~b` matches either, `-a` excludes, `score:>5` filters on votes, etc.
- Tag autocomplete from your own library as you type
- Tag database imported weekly from the public e621 export and the Danbooru API: `1girls`, `2girls` and `female` all find the same files, a broad tag also finds everything under it, and tags a site handed over uncategorised are filed under artist, character, species and the rest
- Tag blacklist (Settings → Blacklist): paste a list of tags to hide, and pick whether it applies to Explore, the gallery, or both

### Controls

- Remappable keyboard shortcuts (Settings → Shortcuts)
- Fullscreen: mouse wheel or pinch to zoom, two fingers or a drag to pan, double-click to reset

## Download

Download GoonCave from the
[latest release](https://github.com/LiukScot/gooncave/releases/latest).

## Development

You need [Node.js](https://nodejs.org/) 24, [Rust](https://www.rust-lang.org/tools/install)
(the repository picks its toolchain) and [FFmpeg](https://ffmpeg.org/download.html),
with `ffmpeg` and `ffprobe` on your `PATH`.

**In the browser**

```bash
npm ci
npm ci --prefix frontend
npm run dev
```

Open `http://127.0.0.1:4100`. Put pictures and videos in `storage/library/`;
the database is in `storage/core/`. Restart the command after frontend changes.

**In the desktop window**

```bash
npm ci --prefix desktop/electron
npm run desktop
```

The window keeps its own database and library in the app's data folder.

The first Linux x86-64 build downloads Microsoft's ONNX Runtime (157.2 MB),
used for WD14 tagging, and checks its SHA-256.

**Checks**

```bash
cargo test --locked -p gooncave-core
cargo clippy --locked -p gooncave-core -p gooncave-desktop --all-targets -- -D warnings
npm --prefix frontend test
npm run test:e2e
npm run test:speed # screens against their standards, see docs/speed-standards.md
npm run test:speed-tools
npm run speed:compare -- origin/main # this checkout against another commit
npm run test:desktop # needs the desktop window installed
```

[What the tests cover](docs/testing.md) lists each suite and the checks to make
by hand. Enable the pre-commit hook with `npm run prepare`. New features go into
`core/`: see [core architecture, API and verification](docs/core.md).

## License

GoonCave is free software: you can redistribute it and modify it under the terms of the GNU General Public License, version 3 or, at your option, any later version. See [LICENSE](LICENSE).
