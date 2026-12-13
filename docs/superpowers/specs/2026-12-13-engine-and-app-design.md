# Download manager engine and app: design

Date: 2026-12-13
Status: approved by Rainer, 2026-12-13
Working name: **Ferrofetch** (my call; the folder stays `JDownloader2ButInRust`)

## Intent

Rainer wants a download manager that does what JDownloader 2's engine and
desktop app do, written in Rust with Tauri 2 and Leptos. It is a new program
with the same job, not a line-by-line translation: its own code, name, icons
and look. Site plugins (per-hoster logic, captchas, premium accounts) come
later; this round is the engine and the app around it.

What he said: "port jdownloader 2 to rust", "rust, tauri 2, leptos",
"engine and app. plugins not yet". Everything below that is not in those
three lines is my proposal.

## Goals

1. Paste or drop links, have them checked and grouped into packages, review
   them, then download them: the link grabber to download list flow.
2. A download engine that is fast and survives trouble: several connections
   per file, resume after a crash or restart, retries, speed limits.
3. Everything the list views let you do in a download manager of this kind:
   start, pause, stop, reorder, prioritise, enable/disable, rename, move,
   reset, delete, search, sort.
4. Archives unpack themselves when a package finishes.
5. State survives restarts. Nothing is lost if the app is killed.
6. Stays light with 10,000 links in the list, on a weak machine too.
7. A plugin seam exists in the engine so site plugins can be added later
   without reworking it.

## Non-goals (this round)

- Site plugins of any kind. Only direct `http://` and `https://` file links
  download. A link the engine cannot resolve to a file is shown as
  "unsupported", not silently dropped.
- Captcha solving, premium account management, reconnect (router IP change).
- Encrypted link containers (DLC, CCF, RSDF). DLC depends on the original
  project's key service and cannot be done standalone.
- Remote control service, browser extension, Click'n'Load listener.
- Event scripting, FTP, HLS/DASH streams, torrents, usenet.
- Auto-update, installers, code signing, macOS/Linux packaging. The code
  stays portable, but only Windows is built and tested now.

## Anti-goals

- Copying the original's source, icons, logo, name or exact screens.
- An engine welded to the UI. It must run and be tested without a window.
- A UI that redraws the whole list on every progress tick.
- Corrupt or half-written files presented as finished.

## Constraints

- Rust 1.97, tauri-cli 2.10, trunk 0.21, wasm-bindgen-cli 0.2.100 and the
  `wasm32-unknown-unknown` target are already installed. Leptos runs
  client-side only (CSR), built by Trunk, hosted in the Tauri webview.
- Clean, modular code: one job per file, folders by area, named constants,
  comments that say why.
- Local-first, free, open source. Licence: MIT OR Apache-2.0 (Rainer's
  decision), so RAR unpacking can be built in.
- Every piece is tested by running it; UI work is checked with screenshots.

## Approaches

**A. Cargo workspace: engine crate + Tauri shell + Leptos UI (picked).**
`core` is a plain Rust library with no Tauri in it. `app` is a thin Tauri 2
shell that turns UI calls into engine calls and engine events into UI
events. `ui` is the Leptos front end. A small `shared` crate holds the data
types both sides send to each other, so they cannot drift apart.
Trade-off: a bit more setup than one crate. In return the engine is tested
headless against a local test server, and a command-line or headless build
later is cheap.

**B. One Tauri crate with the engine inside it.** Least setup. But the
engine could only be exercised through the app, tests get slow and flaky,
and a headless build later means pulling it apart. Dropped.

**C. Engine as a separate background service with a local network API, the
app as its client.** Gives remote control and a web UI for free. Costs a
second process to install, start, secure and keep in step with the app.
Nobody asked for remote control. A keeps this door open, because `core`
could be wrapped in a service later without changes. Dropped for now.

Rainer chose the stack. The layout above is my call.

## Design

### Layout

```
Cargo.toml                workspace
crates/
  shared/                 types sent between engine, shell and UI (serde)
  core/                   the engine (tokio, reqwest); no Tauri, no UI
    src/
      links/              finding links in text, link checking
      packaging/          grouping into packages, packagizer rules, filters
      queue/              download list, ordering, priorities, scheduler
      transfer/           one download: chunks, resume, retry, verify
      throttle/           global and per-download speed limiting
      extract/            archive detection, unpacking, passwords
      storage/            SQLite persistence, settings file
      plugins/            the plugin trait + the built-in direct-HTTP one
      events/             change feed for the UI
      engine.rs           the public handle everything goes through
  app/                    Tauri 2 shell: commands, events, tray, clipboard
  ui/                     Leptos CSR app
    src/
      views/              downloads, link grabber, settings
      components/         tree table, toolbar, status bar, dialogs, graph
      state/              stores fed by engine events
      i18n/               English and German strings
      backend/            the only place that talks to Tauri
docs/
```

### The engine

One `Engine` handle, cloneable, async. Calls go in as methods
(`add_links`, `confirm_packages`, `start`, `pause`, `stop`, `set_priority`,
`move_items`, `remove`, `update_settings`, and so on). Changes come out on
one event stream.

**Link grabber.**
- Input: pasted text, dropped text or files, the clipboard watcher, a text
  file of links. URLs are pulled out of free text, de-duplicated against
  each other and against what is already in either list.
- Each link is checked in the background (a `HEAD`, falling back to a
  ranged `GET` when `HEAD` is refused) for name, size, whether it resumes,
  and whether it is online. Checks run a few at a time, per host limited.
- Links are grouped into packages by cleaned-up file name, so
  `movie.part1.rar` … `movie.part9.rar` land in one package called `movie`.
- Packagizer rules (match on name, host, type, size, source URL; then set
  folder, package name, priority, auto-extract, auto-start, enabled) and
  filter rules (drop what matches) run on every new link.
- Grabbed links wait in the link grabber until confirmed, unless auto-add
  is on. Confirming moves them to the download list.

**Download list.** Packages contain links. Order matters: the scheduler
takes the next runnable link from the top, higher priority first. Each
link has a state: queued, checking, downloading, waiting, needs input,
finished, failed (with reason), skipped, disabled, offline, extracting.
Packages show the roll-up of their links. Pause is global (pause mode,
below); a single link is stopped or disabled, not paused.

**Transfers.**
- A file is split into up to N chunks, each on its own connection using
  range requests. A server that does not support ranges gets one
  connection and no resume.
- Data goes to `name.ext.part`, pre-allocated. Chunk progress is recorded
  beside it, so a restart continues every chunk where it stopped. On
  completion the file is renamed into place.
- If the server's file changes between sessions (size, ETag or
  Last-Modified differ), the download restarts from zero instead of
  stitching two versions together.
- Failures retry with growing waits, up to a limit; a link then fails with
  a readable reason and can be retried by hand or reset.
- File already exists: ask, overwrite, skip, or auto-rename (setting, with
  a per-case dialog when set to ask).
- Checksums: when a link carries a hash (`#md5=…`-style fragment, a hash
  header from the server, or an `.sfv`/`.md5`/`.sha1`/`.sha256` file in
  the same package), the finished file is verified. A mismatch is a
  failure, not a finish.
- Limits: max downloads at once, max per host, max chunks per file, a
  global speed limit, and pause mode (keeps connections alive at a trickle
  so slots are not lost).
- Network settings: proxy list (HTTP and SOCKS5, with a no-proxy option),
  timeouts, user agent, and stored basic-auth logins per host. The proxy
  list is ordered: the first enabled entry is used, the next one only
  when it cannot be reached. No rotation (my call).
- Logins are kept in the Windows Credential Manager, never in the
  settings file; the settings file only lists which hosts have one.
  Archive passwords are low-value and stay in the settings file (my call).
- "Stop after current downloads", "force start" (ignores the slot limit),
  and "resume all / reset" are engine actions.

**Extraction.** When every link of a package is finished, archives in it
are found (zip, 7z, rar including multi-part, tar, gz, bz2, xz, and plain
`.001` split files) and unpacked. Settings: on/off, target (same folder or
subfolder per archive), overwrite rule, delete archives after success,
password list to try. A wrong or missing password asks the user. Progress
and result show on the package.

**Storage.** One SQLite file for both lists, in the app's data folder,
written in small batched transactions a few times a second while
downloading and immediately on structural changes. Settings are one JSON
file, human-readable. Chunk progress lives beside each `.part` file so it
is right even if the database is a moment behind.

**Plugin seam.** A `HostPlugin` trait, shaped now for what site plugins
will need later, so the engine is not reworked for them (my call):
- "can you handle this URL";
- "crawl": one URL may turn into many links (a folder, a page);
- "check": name, size, online;
- "resolve": turn a link into a download request (URL, headers, cookies),
  or answer "wait N seconds" or "ask the user this" instead. The link
  states `waiting` and `needs input` exist in the engine from the start,
  even though the direct-HTTP handler never uses them;
- per-host rules: max connections per file, max downloads at once,
  whether resume works.
The direct-HTTP handler is the only implementation and is compiled in.
Everything crossing the trait is plain serialisable data, so plugins
loaded at runtime stay possible. How they are loaded is a decision for
the plugin round.

**Web pages.** A link that answers with a web page instead of a file is
not downloaded on its own. It shows in the link grabber as "web page" with
two actions: "Scan page for links" (the direct-HTTP handler's crawl: file
links found in the page are added) and "Download anyway" (my call).

**Events.** The engine keeps a change feed. Structural changes (added,
removed, moved, state changed) go out at once. Progress numbers are
batched and sent about four times a second as a list of
`(id, bytes, speed, eta)`, never the whole list.

### The shell (`app`)

- Tauri commands map one-to-one onto engine methods; one event channel
  carries the change feed to the UI.
- System tray: show/hide, start, pause, stop, speed limit toggle, quit.
  Close-to-tray is a setting.
- Clipboard watcher (setting, off by default): new clipboard text with
  links in it goes to the link grabber.
- Notifications when a package finishes or fails.
- "When all downloads finish": do nothing, quit, sleep, or shut down.
  Shut down and sleep show a countdown that can be cancelled.
- Single instance. Links passed on the command line go to the running
  instance.
- On exit: stop transfers cleanly, flush state.

### The UI

Three tabs, the layout people know from download managers of this kind,
drawn in its own style.

```
┌──────────────────────────────────────────────────────────────────────┐
│ ▶ ⏸ ⏹   + Add links   ⇅ Clipboard   ⌕ search…        ⚡ limit  ☼/☾ │
│ [ Downloads ]  [ Link Grabber (12) ]  [ Settings ]                   │
├──────────────────────────────────────────────────────────────────────┤
│ Name                     Size     Host        Status        Speed ETA│
│ ▾ ▣ linux-isos (3)       6.1 GB               ▓▓▓▓▓░░ 62%  8.2M  4m │
│     debian-13.iso        3.9 GB   debian.org  ▓▓▓▓▓▓░ 81%  5.1M  2m │
│     alpine-3.21.iso      210 MB   alpinel…    Finished ✓             │
│     arch-2026.12.iso     2.0 GB   archlin…    Queued                 │
│ ▸ ▣ sample-pack (9)      812 MB               Extracting 40%         │
├──────────────────────────────────────────────────────────────────────┤
│ Properties: name · save to · password · comment · priority           │
├──────────────────────────────────────────────────────────────────────┤
│ ↓ 13.3 MB/s  ╱╲╱‾╲╱  3 running · 14 queued · 6.9 GB left · ETA 9m    │
└──────────────────────────────────────────────────────────────────────┘
```

- **Downloads and Link Grabber** share one tree-table component: packages
  that expand to links, virtualised so only visible rows exist, sortable
  and resizable columns that can be hidden, multi-select with Shift/Ctrl,
  drag to reorder, right-click menu, keyboard shortcuts (Delete, Ctrl+A,
  Ctrl+V to add links, arrows, Enter to open folder).
- Columns: name, size, host, status with progress bar, speed, ETA, loaded,
  connections, priority, save to, added, finished, comment.
- Link Grabber adds: a side panel of quick filters (by host, by file type,
  online/offline) with counts, and "Start all" / "Add selected".
- Add-links dialog: text box, save-to folder, package name, archive
  password, priority, auto-extract, auto-start.
- Properties panel for the selection, collapsible.
- Status bar: total speed, a live speed graph, counts, remaining, ETA.
- Settings: General, Connections and proxies, Link Grabber, Packagizer
  rules, Filter rules, Archive extraction, Logins, Appearance (dark and
  light theme, language, row density), Tray and notifications, plus an
  "All settings" page that lists every key with search.
- English and German from the start; strings live in one place per
  language so more can be added.
- The visual design itself (colours, type, icons) is done with the
  frontend-design process during the build and shown as screenshots.

## Testing

- `core`: unit tests per module, plus integration tests against a local
  test server that can serve ranges, refuse ranges, throttle, drop
  connections mid-file, change the file between requests, and demand
  basic auth. Covers resume after a kill, chunk stitching, checksum
  failure, the limits, and extraction of each archive type including
  passworded and multi-part ones.
- `app` + `ui`: the real window is driven and screenshotted: every tab,
  every settings page, both themes, both languages, the dialogs, the
  context menus, and a 10,000-link list for smoothness.

## Left to the builder

- Crate choices for archives, SQLite, the tree-table virtualisation and
  the speed graph.
- Exact database schema and event type shapes.
- Default values for limits (sensible starting point: 3 downloads at
  once, 4 chunks per file, 1 per-host check at a time).
- Icon set and visual style, within "own look, dark and light".
- Build order. Suggested: shared types → engine transfers → queue and
  storage → link grabber → shell → UI lists → settings → extraction →
  tray and extras.

## Calls I made (approved with the design)

- Working name "Ferrofetch".
- Licence: **decided by Rainer, 2026-12-13: MIT OR Apache-2.0**, with RAR
  unpacking built in (UnRAR's own licence notice ships with the app).
- Plugin trait shaped for crawl, wait and user prompts now.
- Web pages are scanned for links on request, not downloaded blindly.
- Ordered proxy list with fallback, no rotation.
- Logins in the Windows Credential Manager.
- Pause is global only.
- Direct HTTP/HTTPS only; FTP and streams wait for the plugin round.
- No encrypted containers, no Click'n'Load, no remote control this round.
- SQLite for lists, JSON for settings.
- English and German.
- Windows only for building and testing now.
