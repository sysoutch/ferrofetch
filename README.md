<p align="center">
  <img src="crates/app/icons/128x128.png" width="96" height="96" alt="Ferrofetch icon">
</p>

<h1 align="center">Ferrofetch</h1>

<p align="center">
  A download manager for Windows, written in Rust with Tauri 2 and Leptos.
</p>

![The Downloads tab with one package opened, dark theme](docs/screenshots/downloads-dark.png)

> **Status: early development (0.1.0).** The engine and the app work, but nothing has
> been released yet and there are no plugins for specific hosting sites. Expect rough
> edges.

## What it does

- **Downloads** files over HTTP and HTTPS with several connections per file, pause and
  resume, retries, a speed limit, and checksum verification.
- **Link Grabber**: paste or drop links or text, see what is online before anything is
  downloaded, filter by host, file type and availability, then move what you want to
  the download list.
- **Packages**: links are grouped into packages with their own folder, priority and
  archive password.
- **Extraction**: ZIP, 7z, RAR and tar archives are unpacked when a package finishes,
  including multi-part archives.
- **Rules**: packagizer and filter rules decide where files go and which links are
  ignored.
- **Settings** for connections, proxies, logins, extraction and appearance. Passwords
  are kept in the Windows Credential Manager, not in the settings file.
- **English and German**, light and dark theme, comfortable and compact density.

Not there yet: tray icon, clipboard watching, notifications, an action when all
downloads are finished, and plugins for hosting sites.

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

Run the tests:

```powershell
cargo test --workspace
```

## Layout

| Folder | What it holds |
| --- | --- |
| `crates/shared` | Types and pure logic shared by the engine and the interface |
| `crates/core` | The engine: queue, transfers, storage, extraction. No window needed |
| `crates/app` | The Tauri shell that hosts the engine and the window |
| `crates/ui` | The interface, a Leptos app compiled to WebAssembly |
| `crates/testserver` | A local HTTP server used by the tests |
| `docs` | The design and the implementation plan |

## Licence

Ferrofetch's own code is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

RAR archives are unpacked with the UnRAR library by Alexander L. Roshal, which has its
own licence: it may be used freely to unpack RAR archives, but not to build a RAR
compatible archiver. See [THIRD-PARTY.md](THIRD-PARTY.md).

Ferrofetch is an independent project. It is not affiliated with, endorsed by, or
derived from the code of any other download manager.
