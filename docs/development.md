# Development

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

A local build syncs through WebDAV only, and Settings says so. To connect Google
Drive it needs the secret of GoonCave's Google client, which only the owner has.
Git ignores this file:

```toml
# .cargo/config.toml
[env]
GOONCAVE_GOOGLE_CLIENT_SECRET = "…"
```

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

[What the tests cover](testing.md) lists each suite and the checks to make
by hand. Enable the pre-commit hook with `npm run prepare`. New features go into
`core/`: see [core architecture, API and verification](core.md).
