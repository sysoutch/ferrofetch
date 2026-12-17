<p align="center">
  <img src="crates/app/icons/128x128.png" width="96" height="96" alt="Ferrofetch icon">
</p>

<h1 align="center">Ferrofetch</h1>

<p align="center">
  A download manager written in Rust with Tauri 2 and Leptos. Tested on Windows; built
  for Linux and macOS too.
</p>

![The Downloads tab with one package opened, dark theme](docs/screenshots/downloads-dark.png)

> **Status: early development (0.3.0).** A preview is published on the
> [releases page](https://github.com/sysoutch/ferrofetch/releases). Windows is the tested
> platform. The installers for Linux and macOS are built automatically and nobody has run
> them yet. There are no plugins for specific hosting sites. Expect rough edges.

## What it does

- **Downloads** files over HTTP and HTTPS with several connections per file, pause and
  resume, retries, a speed limit, and checksum verification.
- **Link Grabber**: paste or drop links or text, see what is online before anything is
  downloaded, filter by host, file type and availability, then move what you want to
  the download list.
- **Deep scan**: "Scan deeper…" on a web page in the Link Grabber reads that page and
  the pages it links to, one to three levels down, and collects the file links found on
  them (archives, documents, images, audio and video files, disk images and the like)
  into the page's package, where they are checked as usual. It reads pages only on the
  page's own host (the host it lands on, if the page itself redirects), judging every
  other page by where it really ends up after redirects, unless "Also follow links to
  other sites" is ticked; file links are collected wherever they point. From a page on
  the internet it never reads pages on this computer or the local network (judged by the
  address as written; a name that only resolves to such an address is not caught). Pages
  on video-site hosts are skipped. It reads at most 200 pages and collects at most 5,000
  file links per scan, takes at most 2,000 file links and 2,000 other links from one
  page, reads no address twice in a scan, and fetches its pages in the same places as
  the Link Grabber's checks ("checks at once" and "per host", for checks and pages
  together). A login typed into the page's link is sent only with pages of the same
  scheme, host and port (or the same host moved from http up to https), never anywhere
  else. It can be stopped at any time, keeping what it found. It only follows `<a href>`
  links in a page's HTML: it runs no scripts, reads no embedded players or streams, and
  has no code for particular sites.
- **Packages**: links are grouped into packages with their own folder, priority and
  archive password.
- **Extraction**: ZIP, 7z, RAR and tar archives are unpacked when a package finishes,
  including multi-part ZIP and 7z archives. Multi-part RAR is implemented but not
  tested yet: there was no tool at hand to make RAR test files.
- **Rules**: packagizer and filter rules decide where files go and which links are
  ignored.
- **Settings** for connections, proxies, logins, extraction and appearance. Passwords
  are kept in your system's password store (the Credential Manager on Windows, the
  keychain on macOS, the secret service on Linux), not in the settings file.
- **English and German**, light and dark theme, comfortable and compact density.
- **In the background**: a tray icon with start, pause, stop and the speed limit,
  optional clipboard watching, system notifications when a package finishes or fails,
  and an action when all downloads are finished (quit, sleep or shut down, with a
  countdown you can cancel).

Some of this has only been checked by automated tests and in the demo build of the
interface, not seen working in the real app during the end-to-end run: the tray menu,
clipboard watching, notifications appearing on screen, the when-finished countdown, and
drag and drop. The sleep and shutdown commands themselves have never been executed in
any test. The details are in
[docs/testing/2026-12-e2e.md](docs/testing/2026-12-e2e.md) under "Not covered".

Not there yet: plugins for hosting sites, FTP and streams, and builds that have been
tried on Linux or macOS (they are compiled, but nobody has run them).

## Video sites

Ferrofetch can hand pages of video sites to yt-dlp, a separate program that you add yourself in Settings, Video sites. It can be found on
your computer, chosen as a file, or downloaded by Ferrofetch from yt-dlp's official
releases, in which case the file is checked against the SHA-256 sums published with the
release and is not kept if it does not match. This is **off by default**: nothing runs
yt-dlp until you switch it on, and only links to the hosts on the page's list go to it.

- **What can be fetched:** the video, the audio on its own, subtitles in the languages
  you list, the thumbnail and the description, each as its own entry in the Link
  Grabber, for single videos and for playlists. The quality can be capped at 1080p or
  720p, and ffmpeg can be named for formats that need merging. yt-dlp goes through the
  proxy set in Connections, as every other download does. Switching video sites off
  ends video downloads that are running.
- **ffmpeg:** when ffmpeg is installed, Ferrofetch finds it on your computer (or uses
  the file you choose), and most video sites need it, since they offer picture and
  sound only as separate streams that ffmpeg joins.
- **What is not there:** signing in to a site, live streams, a proxy that needs a login
  (video downloads refuse to start with one, rather than put its password on yt-dlp's
  command line), fetching ffmpeg for you, and automatic updates of yt-dlp (there is a
  "Check for update" button for the copy Ferrofetch downloaded).

yt-dlp has its own licence, and you are responsible for what you download with it.

## Screenshots

The screenshots show the interface with built-in demo data.

| Link Grabber | Settings |
| --- | --- |
| ![The Link Grabber with quick filters, light theme](docs/screenshots/link-grabber-light.png) | ![The General settings page, dark theme](docs/screenshots/settings-dark.png) |

![The Downloads tab, light theme](docs/screenshots/downloads-light.png)

## Building

You need Windows 10 or 11 with the WebView2 runtime, the
[Rust toolchain](https://rustup.rs) with the MSVC build tools, and:

```powershell
rustup target add wasm32-unknown-unknown
cargo install trunk tauri-cli
```

Build the app and its installers:

```powershell
cd crates/app
cargo tauri build
```

The program is written to `target/release/ferrofetch.exe` and the installers to
`target/release/bundle`.

To look at the interface alone, with built-in demo data and no engine, run
`trunk serve --config crates/ui/Trunk.toml` and open `http://localhost:1420` in a
browser. The demo data exists only in such a development build (or one built with
`--features demo`); the page inside the app has none.

## Running the tests

```powershell
cargo test --workspace
```

That is the command the build workflow runs, on Windows. The lints are run by hand:

```powershell
cargo clippy --workspace --exclude ferrofetch-ui -- -D warnings
cargo clippy -p ferrofetch-ui --target wasm32-unknown-unknown -- -D warnings
cargo clippy -p ferrofetch-ui --target wasm32-unknown-unknown --release -- -D warnings
```

(The last one checks the interface as it is built for the app, without the demo data.)

The engine's tests run against `crates/testserver`, a local HTTP server that can refuse
ranges, throttle, drop connections and ask for a login. It also runs on its own for
trying the app by hand:

```powershell
cargo run -p ferrofetch-testserver -- --port 8765 --dir <folder>
```

It serves every file in the folder; `.html` files are served as web pages, and files in
a `no-range` subfolder are served without range support.

The video-site tests never run the real yt-dlp: they run `ferrofetch-faketool`, a
stand-in built only with the `test-util` feature of `ferrofetch-core`
(`cargo build -p ferrofetch-core --features test-util --bin ferrofetch-faketool`),
which answers from the URL it is given and never opens a network connection.

## How it was checked

The real app was driven end to end on Windows 11 against that test server: pasting
links, the Link Grabber, page scans, downloads with pause, stop and resume, a kill in
the middle of a download, checksum failures, extraction with password questions, every
settings page in both themes and both languages, and a list of 10,000 links. The video
sites were checked the same way with the stand-in tool in place of yt-dlp. What was
seen, with screenshots and numbers, and what was not covered, is in
[docs/testing/2026-12-e2e.md](docs/testing/2026-12-e2e.md).

## Layout

| Folder | What it holds |
| --- | --- |
| `crates/shared` | Types and pure logic shared by the engine and the interface |
| `crates/core` | The engine: queue, transfers, storage, extraction. No window needed |
| `crates/app` | The Tauri shell that hosts the engine and the window |
| `crates/ui` | The interface, a Leptos app compiled to WebAssembly |
| `crates/testserver` | A local HTTP server used by the tests |
| `docs` | The design, the implementation plan and the end-to-end test results |
| `scripts` | Helpers for maintainers (the crate list in `THIRD-PARTY.md`) |

## Licence

Ferrofetch's own code is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

RAR archives are unpacked with the UnRAR library by Alexander L. Roshal, which has its
own licence: it may be used freely to unpack RAR archives, but not to build a RAR
compatible archiver. [THIRD-PARTY.md](THIRD-PARTY.md) has that licence in full and lists
every third-party crate and compiled-in library with its licence. The installers put
it, with both licence texts, next to the program; Settings > About says where.

Ferrofetch is an independent project. It is not affiliated with, endorsed by, or
derived from the code of any other download manager.
