# Speed standards

The `Playwright speed` CI job opens each screen on a library of 250 pictures and
a video, at the desktop and iPhone viewports, and fails when a number goes over
its standard. Run it locally with `npm run test:speed`. It needs FFmpeg and Rust.

Each screen is opened 5 times in an empty browser, and the job compares the
median. The standards are in [tests/speed/standards.json](../tests/speed/standards.json):
`screens` holds the numbers and `tolerances` how far each may rise.

## Reading a failure

A failure names the screen, the metric and the numbers:

```text
desktop/gallery firstContentMs: measured 1293, standard 309, limit 609
```

| Metric | What it counts | Where to look |
| --- | --- | --- |
| `firstContentMs` | From the start of the page load until the screen shows its content | Work added before the first render |
| `lastThumbnailMs` | Until the last picture on screen has arrived | The thumbnail requests in `speed-requests.json` |
| `actionMs` | From the key or the press of one action until it shows its result, measured after the screen settled. Gallery: a tile video starts playing. Explore: a post opens. File and post views: the next one replaces the current one. `video`: the Play button starts the clip | The handler of that control and what it waits for |
| `requests` | Requests the screen made | A request added or repeated |
| `siteRequests` | Requests that can make the core ask a booru | A new call on opening a post. Boorus answer one at a time, so each extra one delays the others |
| `failedRequests` | Requests that ended without an answer or with status 400 or above | The status in `speed-requests.json` |
| `slowestRequestMs` | The longest single request | The duration in `speed-requests.json` |

`thumbnails without a picture` names the files whose thumbnail did not load. It
has no tolerance.

The job uploads `speed-requests.json` with every request of the last opening:
path, status and duration.

The job also fails when the core held its database for 500 ms or more while a
screen was measured. The message names the job (a background task such as the
duplicate scan or tag recovery) that blocked the screen's requests. The core
prints these holds in its log from 300 ms.

## Moving a standard on purpose

Do this when a change makes a screen faster, or when it must cost more and the
pull request says why.

1. Let the `Playwright speed` job run on the pull request.
2. Download the `speed-measurements` artifact of that run.
3. Replace `tests/speed/standards.json` with its `speed-standards.json`.
4. Commit the file in the same pull request.

Use numbers from the CI job only: a developer's computer runs at another speed.
A new screen fails with `no standard yet` until its numbers are added this way.

## Comparing with the base

The standards have wide limits, because runners differ. The `Speed compared with
the base` CI job finds smaller changes: it builds the base and the pull request
and measures them in turn on the same runner (base, branch, base, branch). Run
it locally with `npm run speed:compare -- origin/main`. It includes your
uncommitted changes.

Each scenario has its own core, and keeps what the earlier ones stored:

| Scenario | What it does |
| --- | --- |
| `import` | Starts on a new library, until every file has its thumbnail |
| `file-list` | Reads the whole file list 25 times, without a browser |
| `duplicates-first` | Scans for duplicates when no file has been read yet |
| `duplicates-again` | Scans again, with the results of the first scan stored |
| `gallery` | Opens the gallery on desktop, scrolls it and opens 5 files |

| Metric | What it counts |
| --- | --- |
| `durationMs`, `openedMs` | How long the work took, and how long the gallery took to show its first file |
| `coreCpuMs`, `toolCpuMs` | CPU used by the core, and by the FFmpeg and FFprobe processes it started. Linux only |
| `ffmpeg`, `ffprobe` | Processes started |
| `fileLists` | Pages of the file list the gallery asked for |
| `droppedFrames`, `longestFrameMs` | Frames missed while scrolling, and the longest wait for one |
| `scriptMs`, `styleMs`, `layoutMs` | Browser time spent on JavaScript, styles and layout |

Only `ffmpeg`, `ffprobe` and `fileLists` can fail the job, and only when both
rounds of the base gave the same number and both rounds of the branch gave a
higher one. The other metrics change from run to run, so they are only reported.

The table is in the summary of the CI run, and every round is in the
`speed-comparison` artifact. When a pull request must raise a count, say why in
its description: the job stays red and the owner decides. Nothing needs to be
updated, because the next pull request is compared with the new base.

When the base cannot complete its first round (for example, the pull request
renames something the scenarios look for), the job says so and compares nothing.
It still fails when the pull request cannot complete one, or when the base fails
after completing its first. The log then shows the end of the core's log.

## Finding the cause

`npm run speed:profile` measures a release build of your checkout, then runs the
scenarios again while recording them. The first run builds everything, so it is
slow. Everything goes to `target/speed-profile/results`:

- `report.md`: the metrics above, measured without recording;
- `gallery.cpuprofile`: where the frontend spends its time. Open it in the
  browser's developer tools;
- `<scenario>.core.json.gz`: where the core spends its time in `import`,
  `file-list` and `duplicates-first`. Open it with `samply load <file>`. Each
  includes the core starting. `duplicates-again` is too short to record.

Recording the core needs Linux, `addr2line` (from binutils) and
[samply](https://github.com/mstange/samply)
(`cargo install --locked samply`), and a kernel setting that lets programs be
recorded. When something is missing, the command records the frontend, says what
to do and ends with an error. If samply says `mmap failed`, use fewer CPUs:
`taskset -c 0-7 npm run speed:profile`.

FFmpeg's time is left out of the core's evidence: it is in `toolCpuMs`.

### Repowise

Repowise is optional. When this repository has an index, and `core`, `frontend`,
the Cargo files and `rust-toolchain.toml` are the ones it indexed, the command
also writes `*.evidence.json` files and prints the `repowise evidence add`
commands that add them to its Performance section. Repowise rebuilds the list of
causes the next time it updates its index.

## What it does not measure

- Booru answers are faked, because a site's speed is not this code's. The number
  of requests per detail view is measured instead; `core/src/files.rs` has a test
  for how many of them reach e621.
- The iPhone viewport runs in Chromium on the runner, not in WebKit on a phone.
- The core is a debug build and the library is far smaller than a real one, so
  the numbers show changes, not the times a person sees.
