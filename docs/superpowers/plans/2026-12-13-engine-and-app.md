# Ferrofetch Engine and App Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows desktop download manager (link grabber, package queue, multi-connection resumable downloads, auto-extract) in Rust with Tauri 2 and Leptos, with no site plugins yet.

**Architecture:** Cargo workspace. `core` is a headless async engine with one `Engine` handle and one event stream. `app` is a thin Tauri 2 shell mapping commands and events one-to-one. `ui` is a Leptos CSR app built by Trunk. `shared` holds every type that crosses a boundary plus the pure list-view logic, so it is tested on the host.

**Tech Stack:** Rust 1.97, tokio, reqwest (rustls, socks, stream), rusqlite (bundled), serde, Tauri 2 (tauri-cli 2.10), Leptos (csr), Trunk 0.21, axum (test server only). Add dependencies with `cargo add` at their current release; do not pin old versions.

**Spec:** `docs/superpowers/specs/2026-12-13-engine-and-app-design.md`

## Global Constraints

- Original code, name ("Ferrofetch"), icons and look. Nothing copied from JDownloader.
- Licence `MIT OR Apache-2.0` in every `Cargo.toml`; `LICENSE-MIT`, `LICENSE-APACHE`, and `THIRD-PARTY.md` carrying the UnRAR licence notice.
- `core` never depends on `tauri` or `leptos`. `ui` talks to Tauri only inside `ui/src/backend/`.
- Only `http://` and `https://` links download. Anything else is shown as `Availability::Unsupported`, never dropped.
- One job per file, folders by area, named constants (no magic numbers), comments say why.
- Windows only is built and tested. No platform-specific code outside `app` and `core/src/storage/secrets.rs`.
- Progress goes to the UI as `EngineEvent::Progress` batches every `PROGRESS_INTERVAL_MS = 250`; never a full list.
- Defaults: `max_downloads = 3`, `max_chunks = 4`, `max_per_host = 2`, `check_parallel = 4`, `check_per_host = 1`, `max_retries = 5`, `PAUSE_TRICKLE_BPS = 10 * 1024`.
- UI strings exist in English and German; no literal user-facing text in components.
- Workspace `default-members` excludes `crates/ui` (it builds for `wasm32-unknown-unknown` through Trunk).
- Commit after every task. Never push.
- Every task is tracked in Taskitty (`taskitty.json` workspace): start before the first edit, finish with what was verified.

## Review Focus

1. Save folder unwritable or disk full mid-download: link fails with a readable reason, `.part` and its state are kept, other downloads continue. (Task 5)
2. Unsafe or clashing file names (`a/b?.zip`, `CON.txt`, 300-character names, `..\x` from `Content-Disposition`, two links with the same name in one package): names are sanitised, kept inside the save folder, made unique. (Task 2, Task 9)
3. Server sends no `Content-Length`: one connection, size unknown, progress without percent, still finishes and verifies. (Task 3)
4. Server answers `200` to a ranged request, or a wrong `Content-Range`: falls back to one connection, never writes at wrong offsets. (Task 3)
5. Archive entries that escape the target folder (`..\..\evil.exe`, absolute paths): entry is skipped, extraction reports it, nothing is written outside. (Task 10)

---

## File Map

```
Cargo.toml  LICENSE-MIT  LICENSE-APACHE  THIRD-PARTY.md  README.md  .gitignore
crates/shared/src/
  lib.rs  ids.rs  link.rs  package.rs  settings.rs  rules.rs  events.rs  requests.rs
  view/{mod.rs, rows.rs, sort.rs, selection.rs, window.rs, format.rs, filters.rs}
crates/testserver/src/{lib.rs, main.rs, routes.rs, behaviour.rs}
crates/core/src/
  lib.rs  engine.rs  error.rs  constants.rs
  transfer/{mod.rs, plan.rs, part_file.rs, state_file.rs, worker.rs, download.rs, retry.rs, exists.rs, checksum.rs, filename.rs}
  throttle/{mod.rs, bucket.rs}
  storage/{mod.rs, db.rs, schema.rs, lists.rs, settings_file.rs, secrets.rs}
  queue/{mod.rs, model.rs, scheduler.rs, actions.rs, progress.rs}
  links/{mod.rs, extract.rs, dedupe.rs, checker.rs}
  plugins/{mod.rs, host_plugin.rs, direct_http.rs, registry.rs}
  packaging/{mod.rs, grouping.rs, packagizer.rs, filter.rs, grabber.rs}
  extract/{mod.rs, detect.rs, safe_path.rs, zip.rs, sevenz.rs, rar.rs, tar.rs, split.rs, passwords.rs, runner.rs}
  events/{mod.rs, feed.rs}
crates/core/tests/{transfer.rs, resume.rs, limits.rs, queue.rs, grabber.rs, extract.rs, persistence.rs}
crates/app/  (Tauri: tauri.conf.json, capabilities/, icons/, build.rs)
  src/{main.rs, lib.rs, state.rs, commands/{mod.rs, lists.rs, control.rs, settings.rs, prompts.rs}, events.rs, tray.rs, clipboard.rs, notify.rs, on_finish.rs, cli.rs}
crates/ui/  (index.html, Trunk.toml, styles/{tokens.css, base.css, components/*.css})
  src/{main.rs, app.rs, backend/{mod.rs, tauri.rs, mock.rs, fixtures.rs}, state/{mod.rs, lists.rs, run.rs, settings.rs, ui_prefs.rs},
       i18n/{mod.rs, en.rs, de.rs}, views/{downloads.rs, grabber.rs, settings/{mod.rs, general.rs, connections.rs, grabber.rs, packagizer.rs, filters.rs, extraction.rs, logins.rs, appearance.rs, tray.rs, all.rs}},
       components/{toolbar.rs, tabs.rs, status_bar.rs, speed_graph.rs, properties.rs, context_menu.rs, dialogs/{add_links.rs, file_exists.rs, password.rs, confirm.rs, countdown.rs}, tree_table/{mod.rs, header.rs, row.rs, cells.rs, drag.rs, keys.rs}, form/{mod.rs, field.rs, rule_editor.rs}}}
```

---

### Task 1: Workspace and shared types

**Files:** Create root files, `crates/shared/**` (all but `view/`).

**Interfaces — Produces** (all `Serialize + Deserialize + Clone + Debug + PartialEq`):

```rust
pub struct LinkId(pub u64);  pub struct PackageId(pub u64);
pub enum ListKind { Grabber, Downloads }
pub enum Priority { Lowest, Lower, Default, Higher, Highest }            // Ord, Default = Default
pub enum Availability { Unknown, Online, Offline, WebPage, Unsupported }
pub enum LinkState { Queued, Checking, Downloading, Waiting { seconds_left: u32 },
    NeedsInput { prompt_id: u64 }, Finished, Failed { reason: String },
    Skipped { reason: String }, Offline, Stopped }
pub enum ChecksumKind { Crc32, Md5, Sha1, Sha256 }
pub struct Checksum { pub kind: ChecksumKind, pub hex: String }
pub struct LinkInfo { pub id: LinkId, pub package_id: PackageId, pub url: String, pub name: String,
    pub host: String, pub size: Option<u64>, pub state: LinkState, pub availability: Availability,
    pub enabled: bool, pub priority: Priority, pub resumable: Option<bool>, pub checksum: Option<Checksum>,
    pub bytes_loaded: u64, pub speed_bps: u64, pub eta_secs: Option<u64>, pub connections: u8,
    pub added_at: i64, pub finished_at: Option<i64>, pub comment: String }
pub enum ExtractState { Idle, Extracting { percent: u8 }, Done, Failed { reason: String }, NeedsPassword { prompt_id: u64 } }
pub struct PackageInfo { pub id: PackageId, pub list: ListKind, pub name: String, pub save_to: String,
    pub comment: String, pub priority: Priority, pub archive_password: Option<String>,
    pub auto_extract: bool, pub extract_state: ExtractState, pub links: Vec<LinkId>, pub added_at: i64 }
pub enum RunState { Stopped, Running, Paused, StoppingAfterCurrent }
pub struct ProgressTick { pub id: LinkId, pub bytes_loaded: u64, pub speed_bps: u64, pub eta_secs: Option<u64>, pub connections: u8 }
pub enum PromptKind { FileExists { path: String }, ArchivePassword { archive: String }, Plugin { text: String } }
pub struct UserPrompt { pub id: u64, pub kind: PromptKind }
pub enum PromptAnswer { Overwrite, Skip, Rename, Password(String), Text(String), Cancel }
pub enum Notice { PackageFinished { name: String }, PackageFailed { name: String, reason: String }, AllFinished }
pub enum EngineEvent { PackagesUpserted(Vec<PackageInfo>), LinksUpserted(Vec<LinkInfo>),
    Removed { packages: Vec<PackageId>, links: Vec<LinkId> },
    Reordered { list: ListKind, packages: Vec<PackageId> }, Progress(Vec<ProgressTick>),
    RunStateChanged(RunState), SettingsChanged(Settings), Prompt(UserPrompt), PromptClosed(u64), Notice(Notice) }
pub struct Snapshot { pub packages: Vec<PackageInfo>, pub links: Vec<LinkInfo>, pub run_state: RunState, pub settings: Settings }
// requests.rs
pub struct Selection { pub packages: Vec<PackageId>, pub links: Vec<LinkId> }
pub struct AddLinksRequest { pub text: String, pub save_to: Option<String>, pub package_name: Option<String>,
    pub archive_password: Option<String>, pub priority: Priority, pub auto_extract: Option<bool>, pub auto_start: bool }
pub enum MoveTarget { Top, Bottom, Up, Down, Before(PackageId), IntoPackage { package: PackageId, index: usize } }
pub enum RemoveMode { ListOnly, WithFiles }
pub struct PackagePatch { pub id: PackageId, pub name: Option<String>, pub save_to: Option<String>, pub comment: Option<String>,
    pub archive_password: Option<Option<String>>, pub auto_extract: Option<bool> }
pub struct LinkPatch { pub id: LinkId, pub name: Option<String>, pub comment: Option<String> }
// settings.rs — every struct implements Default with the Global Constraints values
pub enum FileExistsPolicy { Ask, Overwrite, Skip, Rename }      // default Ask
pub enum OnFinish { Nothing, Quit, Sleep, Shutdown }
pub enum ProxyKind { Http, Socks5 }
pub struct ProxyEntry { pub enabled: bool, pub kind: ProxyKind, pub host: String, pub port: u16, pub username: Option<String> }
pub enum ExtractTarget { SameFolder, SubfolderPerArchive }
pub enum Theme { Dark, Light, System }   pub enum Language { En, De }   pub enum Density { Compact, Comfortable }
pub struct Settings { pub general: GeneralSettings, pub connection: ConnectionSettings, pub grabber: GrabberSettings,
    pub packagizer: Vec<PackagizerRule>, pub filters: Vec<FilterRule>, pub extraction: ExtractionSettings,
    pub login_hosts: Vec<LoginHost>, pub appearance: AppearanceSettings, pub tray: TraySettings }
// GeneralSettings { download_dir, max_downloads, max_per_host, max_chunks, speed_limit_bps: Option<u64>, speed_limit_enabled,
//   file_exists: FileExistsPolicy, autostart_on_launch, max_retries, on_finish: OnFinish }
// ConnectionSettings { proxies: Vec<ProxyEntry>, connect_timeout_secs (30), read_timeout_secs (60), user_agent }
// GrabberSettings { clipboard_watch (false), auto_add (false), check_parallel, check_per_host }
// ExtractionSettings { enabled (true), target: ExtractTarget, overwrite (false), delete_archives (false), passwords: Vec<String> }
// LoginHost { host, username }   AppearanceSettings { theme, language, density }
// TraySettings { close_to_tray (false), notify_finished (true), notify_failed (true) }
// rules.rs
pub enum TextMatch { Contains(String), Wildcard(String), Regex(String) }
pub struct RuleConditions { pub file_name: Option<TextMatch>, pub host: Option<TextMatch>, pub source_url: Option<TextMatch>,
    pub extensions: Vec<String>, pub min_size: Option<u64>, pub max_size: Option<u64> }
pub struct RuleActions { pub save_to: Option<String>, pub package_name: Option<String>, pub priority: Option<Priority>,
    pub auto_extract: Option<bool>, pub auto_start: Option<bool>, pub enabled: Option<bool> }
pub struct PackagizerRule { pub name: String, pub enabled: bool, pub when: RuleConditions, pub then: RuleActions }
pub struct FilterRule { pub name: String, pub enabled: bool, pub when: RuleConditions }
```

- [ ] **Step 1:** Create the workspace `Cargo.toml` (members `crates/shared`, `crates/testserver`, `crates/core`, `crates/app`, `crates/ui`; `default-members` without `ui`; `[workspace.package] license = "MIT OR Apache-2.0"`, `edition = "2021"`), licence files, `.gitignore` (`target/`, `dist/`, `crates/app/gen/`), and empty lib crates for all five so the workspace resolves.
- [ ] **Step 2:** Write failing tests in `crates/shared/src/lib.rs` `#[cfg(test)]`:

```rust
#[test] fn settings_default_values() { let s = Settings::default();
    assert_eq!((s.general.max_downloads, s.general.max_chunks, s.general.max_per_host, s.general.max_retries), (3, 4, 2, 5));
    assert_eq!(s.general.file_exists, FileExistsPolicy::Ask); assert!(!s.grabber.clipboard_watch); assert!(s.extraction.enabled); }
#[test] fn settings_json_tolerates_missing_fields() { let s: Settings = serde_json::from_str("{}").unwrap(); assert_eq!(s, Settings::default()); }
#[test] fn event_round_trips() { /* every EngineEvent variant: to_string -> from_str == original */ }
#[test] fn priority_orders_highest_last() { assert!(Priority::Highest > Priority::Default && Priority::Default > Priority::Lowest); }
```

- [ ] **Step 3:** Run `cargo test -p ferrofetch-shared`; expect compile failure.
- [ ] **Step 4:** Implement the types. Every settings struct uses `#[serde(default)]`. Enums use `#[serde(tag = "type", content = "value", rename_all = "snake_case")]` so the UI sees one shape.
- [ ] **Step 5:** Run `cargo test -p ferrofetch-shared`; expect PASS. `cargo build` for the default members; expect success.
- [ ] **Step 6:** Commit `chore: workspace and shared types`.

### Task 2: Test server and single-connection transfer

**Files:** `crates/testserver/**`, `crates/core/src/{lib.rs, error.rs, constants.rs}`, `transfer/{mod.rs, part_file.rs, filename.rs, download.rs}`, `crates/core/tests/transfer.rs`.

**Interfaces — Produces:**

```rust
// testserver
pub struct Behaviour { pub ranges: bool, pub content_length: bool, pub throttle_bps: Option<u64>, pub drop_after: Option<u64>,
    pub fail_first: u32, pub basic_auth: Option<(String, String)>, pub etag: Option<String>, pub ignore_range: bool,
    pub wrong_content_range: bool, pub content_disposition: Option<String>, pub content_type: String, pub head_allowed: bool }
pub struct TestServer; impl TestServer {
    pub async fn start() -> TestServer;                 // binds 127.0.0.1:0
    pub fn add_file(&self, path: &str, bytes: Vec<u8>, b: Behaviour) -> String;   // returns full URL
    pub fn add_page(&self, path: &str, html: &str) -> String;
    pub fn set_behaviour(&self, path: &str, b: Behaviour);  pub fn replace_file(&self, path: &str, bytes: Vec<u8>);
    pub fn hits(&self, path: &str) -> u32;  pub fn max_parallel(&self, path: &str) -> u32;  pub fn max_parallel_total(&self) -> u32; }
pub fn pattern_bytes(len: usize, seed: u8) -> Vec<u8>;   // deterministic content for comparisons
// main.rs: `ferrofetch-testserver --port 8765 --dir <folder>` serves a folder with ranges, for manual end-to-end runs
// core
pub enum TransferError { Network(String), Http(u16), Disk(String), Changed, Checksum, Cancelled, Unsupported(String) }  // thiserror, Display is the user-facing reason
pub fn sanitize_file_name(raw: &str) -> String;          // transfer/filename.rs
pub fn file_name_from_response(url: &Url, content_disposition: Option<&str>) -> String;
pub struct DownloadRequest { pub url: Url, pub headers: Vec<(String, String)>, pub target: PathBuf, pub max_chunks: u8,
    pub basic_auth: Option<(String, String)>, pub expected: Option<Checksum> }
pub trait ProgressSink: Send + Sync { fn add(&self, bytes: u64); fn set_total(&self, total: Option<u64>); fn set_connections(&self, n: u8); }
pub async fn run_download(client: &reqwest::Client, req: DownloadRequest, sink: Arc<dyn ProgressSink>,
    limiter: Arc<Limiter>, cancel: CancellationToken) -> Result<PathBuf, TransferError>;   // returns the final path
```

`Limiter` arrives in Task 4; in this task define it in `throttle/mod.rs` as a struct with `Limiter::unlimited()` and `async fn take(&self, n: usize)` that returns at once.

- [ ] **Step 1:** Build `testserver` (axum). Test in its own crate: `serves_ranges` (`Range: bytes=10-19` returns 206 and the right ten bytes), `counts_parallel` (two overlapping requests give `max_parallel == 2`).
- [ ] **Step 2:** Write failing tests in `core/tests/transfer.rs`:

```rust
#[tokio::test] async fn downloads_file_and_renames_part() { /* 1 MiB, max_chunks 1: result bytes == source; "<name>.part" gone */ }
#[tokio::test] async fn http_404_is_http_error() { /* Err(TransferError::Http(404)); no file, no .part */ }
#[tokio::test] async fn basic_auth_is_sent() { /* server demands u/p: Ok with creds, Err(Http(401)) without */ }
#[tokio::test] async fn cancel_keeps_part_file() { /* throttled server, cancel after 100 ms: Err(Cancelled), .part exists */ }
#[test] fn sanitizes_names() {
    assert_eq!(sanitize_file_name("a/b?.zip"), "a_b_.zip"); assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
    assert_eq!(sanitize_file_name("..\\x"), "x"); assert!(sanitize_file_name(&"a".repeat(300)).len() <= 200); assert_eq!(sanitize_file_name(""), "download"); }
#[test] fn content_disposition_cannot_escape() { /* filename="..\..\evil.exe" -> "evil.exe"; filename*=UTF-8''na%C3%AFve.zip -> "naïve.zip" */ }
```

- [ ] **Step 3:** Run `cargo test -p ferrofetch-core --test transfer`; expect compile failure.
- [ ] **Step 4:** Implement. `part_file.rs`: `PartFile::create(target, len: Option<u64>)` pre-allocates with `set_len`, `write_at(offset, &[u8])`, `finish()` flushes and renames `target.part` to `target`. `MAX_FILE_NAME_LEN = 200`.
- [ ] **Step 5:** Run the tests; expect PASS.
- [ ] **Step 6:** Commit `feat(core): test server and single-connection transfer`.

### Task 3: Chunks, resume, and changed-file detection

**Files:** `transfer/{plan.rs, state_file.rs, worker.rs}`, modify `download.rs`; `crates/core/tests/resume.rs`.

**Interfaces — Produces:**

```rust
pub struct ChunkPlan { pub chunks: Vec<ChunkRange> }   pub struct ChunkRange { pub start: u64, pub end: u64, pub done: u64 }
pub fn plan_chunks(total: u64, max_chunks: u8) -> ChunkPlan;     // MIN_CHUNK_SIZE = 1 MiB: smaller files get fewer chunks
pub struct TransferState { pub url: String, pub total: Option<u64>, pub etag: Option<String>, pub last_modified: Option<String>, pub chunks: Vec<ChunkRange> }
// stored as "<target>.part.state" (JSON), rewritten atomically at most every STATE_FLUSH_MS = 1000 and on stop
```

- [ ] **Step 1:** Write failing tests:

```rust
#[test] fn plan_splits_evenly() { let p = plan_chunks(10 << 20, 4); assert_eq!(p.chunks.len(), 4);
    assert_eq!(p.chunks[0].start, 0); assert_eq!(p.chunks[3].end, (10 << 20) - 1); /* contiguous, no overlap */ }
#[test] fn small_file_gets_one_chunk() { assert_eq!(plan_chunks(500_000, 4).chunks.len(), 1); }
#[tokio::test] async fn four_chunks_use_four_connections() { /* 8 MiB throttled: server.max_parallel == 4; bytes identical */ }
#[tokio::test] async fn resumes_after_cancel() { /* cancel at ~40%, run again: identical bytes; second run requested < 70% of the file */ }
#[tokio::test] async fn resumes_after_dropped_connection() { /* drop_after 1 MiB: one run_download call still ends Ok (worker retries in place, CHUNK_RETRIES = 3) */ }
#[tokio::test] async fn changed_file_restarts_from_zero() { /* cancel, server.replace_file + new etag, run again: bytes == new file */ }
#[tokio::test] async fn no_ranges_means_one_connection() { /* ranges:false, max_chunks 4: max_parallel == 1, Ok */ }
#[tokio::test] async fn no_content_length_still_finishes() { /* sink.set_total(None) was called; bytes identical */ }
#[tokio::test] async fn server_ignoring_range_falls_back() { /* ignore_range:true: Ok, bytes identical, max_parallel == 1 after fallback */ }
#[tokio::test] async fn wrong_content_range_falls_back() { /* wrong_content_range:true: Ok, bytes identical */ }
```

- [ ] **Step 2:** Run `cargo test -p ferrofetch-core --test resume`; expect FAIL.
- [ ] **Step 3:** Implement. Probe first with `GET` + `Range: bytes=0-0`; ranges are trusted only on `206` with a `Content-Range` whose total matches. Each worker checks its own `206` and `Content-Range` start before writing; a mismatch cancels all workers, deletes the state, and restarts single-connection. Resume is allowed only when stored `total`, `etag` and `last_modified` all equal the probe.
- [ ] **Step 4:** Run `cargo test -p ferrofetch-core`; expect PASS.
- [ ] **Step 5:** Commit `feat(core): chunked transfers with resume`.

### Task 4: Speed limiting and pause mode

**Files:** `throttle/{mod.rs, bucket.rs}`; `crates/core/tests/limits.rs`.

**Interfaces — Produces:**

```rust
impl Limiter { pub fn unlimited() -> Arc<Limiter>; pub fn set_limit(&self, bps: Option<u64>); pub fn set_paused(&self, paused: bool);
    pub async fn take(&self, n: usize); }     // paused => PAUSE_TRICKLE_BPS regardless of limit
```

- [ ] **Step 1:** Failing tests: `bucket_refills_at_rate` (pure, with an injected clock: 1000 bps, after 500 ms 500 tokens are available); `limit_holds_total_speed` (two parallel 1 MiB downloads at 512 KiB/s total take 3.2 s to 5 s); `pause_trickles_and_resume_recovers` (paused for 1 s moves under 30 KiB; unpausing finishes the file).
- [ ] **Step 2:** Run; expect FAIL. **Step 3:** Implement a token bucket shared by all workers; workers read in `READ_BLOCK = 16 * 1024` pieces and call `take` per piece. **Step 4:** Run; expect PASS.
- [ ] **Step 5:** Commit `feat(core): global speed limit and pause mode`.

### Task 5: Retries, existing files, checksums

**Files:** `transfer/{retry.rs, exists.rs, checksum.rs}`, modify `download.rs`; extend `tests/transfer.rs`.

**Interfaces — Produces:**

```rust
pub struct RetryPolicy { pub max_retries: u32 }   // wait = min(RETRY_BASE_SECS(2) * 2^attempt, RETRY_MAX_SECS(60))
pub fn is_retryable(e: &TransferError) -> bool;   // Network, Http 408/429/5xx: yes; Disk, Changed, Checksum, Cancelled, other 4xx: no
pub enum ExistsDecision { Overwrite, Skip, RenameTo(PathBuf) }
pub fn next_free_name(target: &Path) -> PathBuf;  // "a.zip" -> "a (2).zip" -> "a (3).zip"
pub async fn verify(path: &Path, expected: &Checksum) -> Result<(), TransferError>;
pub fn checksum_from_url(url: &Url) -> Option<Checksum>;                 // fragment "#md5=", "#sha1=", "#sha256=", "#crc32="
pub fn checksum_from_headers(h: &HeaderMap) -> Option<Checksum>;         // "Digest", "Content-MD5", "X-Checksum-Sha256"
pub fn parse_checksum_file(name: &str, text: &str) -> Vec<(String, Checksum)>;   // .sfv .md5 .sha1 .sha256
pub async fn run_with_retries(..same as run_download.., policy: RetryPolicy, on_wait: impl Fn(u32)) -> Result<PathBuf, TransferError>;
```

- [ ] **Step 1:** Failing tests: `retries_then_succeeds` (`fail_first: 2` with 503: Ok, `hits == 3`; test builds use `RETRY_BASE_SECS` scaled by a `RetryPolicy::for_tests()` of 10 ms); `gives_up_after_max` (`fail_first: 99`, `max_retries: 2`: `Err(Http(503))`, `hits == 3`); `does_not_retry_404`; `next_free_name_counts_up`; `checksum_match_ok` and `checksum_mismatch_fails` (`Err(Checksum)`, target file not present, `.part` removed); `parses_sfv_and_md5_files`; `checksum_from_url_fragment`; `unwritable_folder_is_disk_error` (target under a path that is a file: `Err(Disk(_))`, message names the path); `disk_error_keeps_part` (a `PartFile` writer wrapper that fails after N bytes: `Err(Disk)`, `.part` and `.part.state` exist).
- [ ] **Step 2:** Run; expect FAIL. **Step 3:** Implement; the existing-file question itself is asked by the queue (Task 7), this task supplies the pieces. **Step 4:** Run `cargo test -p ferrofetch-core`; expect PASS.
- [ ] **Step 5:** Commit `feat(core): retries, existing files, checksums`.

### Task 6: Storage

**Files:** `storage/**`; `crates/core/tests/persistence.rs`.

**Interfaces — Produces:**

```rust
pub struct Store; impl Store {
    pub fn open(data_dir: &Path) -> Result<Store>;                    // "<data_dir>/lists.sqlite", WAL mode, schema version table
    pub fn load(&self) -> Result<(Vec<PackageInfo>, Vec<LinkInfo>)>;  // packages in list order, package.links in order
    pub fn save_batch(&self, changes: &ChangeSet) -> Result<()>;      // one transaction
    pub fn next_ids(&self) -> Result<(u64, u64)>; }
pub struct ChangeSet { pub upsert_packages: Vec<(PackageInfo, i64 /*position*/)>, pub upsert_links: Vec<LinkInfo>,
    pub remove_packages: Vec<PackageId>, pub remove_links: Vec<LinkId> }
pub fn load_settings(data_dir: &Path) -> Settings;                    // "<data_dir>/settings.json"; missing or broken file => defaults, broken file kept as settings.json.bad
pub fn save_settings(data_dir: &Path, s: &Settings) -> Result<()>;    // write temp file, then rename
pub trait SecretStore: Send + Sync { fn get(&self, host: &str) -> Option<String>; fn set(&self, host: &str, password: &str) -> Result<()>; fn delete(&self, host: &str) -> Result<()>; }
pub struct KeyringSecrets;   // `keyring` crate, service name "Ferrofetch"
pub struct MemorySecrets;    // tests
```

- [ ] **Step 1:** Failing tests: `round_trips_lists_in_order` (3 packages, 7 links, reopen: equal, same order); `transient_states_reset_on_load` (a link saved as `Downloading` or `Checking` loads as `Queued`; `speed_bps == 0`); `remove_package_removes_its_links`; `broken_settings_fall_back_to_defaults` (and `settings.json.bad` exists); `settings_write_is_atomic` (no temp file left); `passwords_never_in_settings_json` (set a login through the engine-facing helper `set_login(host, user, password)`: file text contains host and user, not the password; `MemorySecrets::get(host)` returns it).
- [ ] **Step 2:** Run; expect FAIL. **Step 3:** Implement. Proxy passwords use the same `SecretStore` under key `proxy:<host>:<port>`. **Step 4:** Run; expect PASS.
- [ ] **Step 5:** Commit `feat(core): SQLite lists, settings file, secret store`.

### Task 7: Queue, scheduler, and the Engine handle

**Files:** `queue/**`, `events/**`, `engine.rs`; `crates/core/tests/queue.rs`.

**Interfaces — Produces:**

```rust
pub struct EngineConfig { pub data_dir: PathBuf, pub secrets: Arc<dyn SecretStore>, pub retry_scale_ms: Option<u64> /* tests */ }
#[derive(Clone)] pub struct Engine; impl Engine {
    pub async fn open(cfg: EngineConfig) -> Result<Engine>;
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<EngineEvent>;
    pub async fn snapshot(&self) -> Snapshot;
    pub async fn add_links(&self, req: AddLinksRequest) -> Result<()>;            // Task 9 fills the grabber path
    pub async fn confirm(&self, sel: Selection) -> Result<()>;                    // Grabber -> Downloads; empty selection = all
    pub async fn start(&self); pub async fn stop(&self); pub async fn set_paused(&self, paused: bool);
    pub async fn stop_after_current(&self, on: bool);
    pub async fn force_start(&self, sel: Selection); pub async fn stop_items(&self, sel: Selection);
    pub async fn reset(&self, sel: Selection);                                     // deletes .part and state, back to Queued
    pub async fn retry(&self, sel: Selection);                                     // Failed/Skipped -> Queued, keeps .part
    pub async fn remove(&self, sel: Selection, mode: RemoveMode);
    pub async fn set_enabled(&self, sel: Selection, enabled: bool);
    pub async fn set_priority(&self, sel: Selection, p: Priority);
    pub async fn move_items(&self, sel: Selection, to: MoveTarget);
    pub async fn sort_list(&self, list: ListKind, column: String, ascending: bool); // makes a UI sort the real order
    pub async fn update_package(&self, p: PackagePatch); pub async fn update_link(&self, p: LinkPatch);
    pub async fn merge_packages(&self, sel: Selection, name: String); pub async fn split_to_new_package(&self, links: Vec<LinkId>, name: String);
    pub async fn update_settings(&self, s: Settings); 
    pub async fn set_login(&self, host: String, user: String, password: String); pub async fn remove_login(&self, host: String);
    pub async fn answer_prompt(&self, id: u64, answer: PromptAnswer);
    pub async fn scan_page(&self, link: LinkId); pub async fn download_anyway(&self, link: LinkId);   // Task 8/9
    pub async fn shutdown(&self); }                                                // stop transfers, flush store and state files
```

The engine is one actor task owning the model (`queue/model.rs`); `Engine` methods send messages to it. Scheduler rule: among enabled `Queued` links in the Downloads list, take the highest `max(link.priority, package.priority)`, ties by list order, while running count < `max_downloads` and that host's count < `max_per_host`. Forced links ignore both limits. `StoppingAfterCurrent` starts nothing new and becomes `Stopped` when the last transfer ends. Persistence: structural changes are saved at once; progress is saved every `STORE_FLUSH_MS = 2000`.

- [ ] **Step 1:** Failing tests (each uses `TestServer`, a temp `data_dir`, `MemorySecrets`, and a helper `wait_for(&mut rx, |e| ..)` with a 10 s timeout):

```rust
async fn respects_max_downloads()   // 6 throttled links, max_downloads 2: server.max_parallel_total() == 2, all Finished
async fn respects_max_per_host()    // max_downloads 4, max_per_host 1, one host: never more than 1 link downloading
async fn order_and_priority()       // max_downloads 1; C set Highest: finish order C, A, B
async fn disabled_links_are_skipped_by_scheduler()
async fn force_start_ignores_limits()
async fn stop_after_current_lets_running_finish_only()   // ends RunState::Stopped with 1 Finished, 2 Queued
async fn stop_then_start_resumes()  // bytes identical; second run fetched less than the whole file
async fn move_items_top_bottom_up_down_and_into_package()   // asserts Reordered events and snapshot order
async fn progress_is_batched()      // no two Progress events closer than 200 ms; ticks only for downloading links
async fn file_exists_ask_prompts_and_honours_answer()   // Prompt(FileExists); answer Rename -> "name (2).ext"; Skip -> Skipped; Overwrite -> replaced
async fn failed_link_has_reason_and_retry_works()
async fn reset_deletes_part_and_requeues()
async fn remove_with_files_deletes_part_and_finished_file()
async fn survives_kill()            // drop the Engine without shutdown mid-download, open again on the same data_dir: lists equal, link Queued, start finishes with identical bytes
async fn all_finished_emits_notices()   // Notice::PackageFinished then Notice::AllFinished, RunState::Stopped
async fn settings_change_applies_live() // raising max_downloads while running starts more transfers; speed limit change reaches the Limiter
async fn stored_login_is_used()     // set_login for the server's host: basic-auth file downloads
async fn proxy_fallback_order()     // first proxy unreachable (closed port), second is a local HTTP proxy from testserver: download succeeds through it
```

Add `TestServer::start_proxy()` (a minimal HTTP forward proxy counting requests) to `testserver` for the last test.

- [ ] **Step 2:** Run `cargo test -p ferrofetch-core --test queue`; expect FAIL.
- [ ] **Step 3:** Implement. In this task `add_links` takes each URL in `text` (one per line) straight into the Downloads list as one package, so the queue is testable before the grabber exists; Task 9 replaces that path.
- [ ] **Step 4:** Run `cargo test -p ferrofetch-core`; expect PASS.
- [ ] **Step 5:** Commit `feat(core): queue, scheduler and engine handle`.

### Task 8: Link finding, plugin seam, link checking

**Files:** `links/**`, `plugins/**`.

**Interfaces — Produces:**

```rust
pub fn find_urls(text: &str) -> Vec<Url>;            // http/https/ftp and bare "www." hosts; trims trailing ).,;'" ; keeps order; no duplicates
pub fn normalize_for_dedupe(u: &Url) -> String;      // lower-case host, no fragment, default port removed
pub struct HostRules { pub max_chunks: Option<u8>, pub max_downloads: Option<u8>, pub resumable: Option<bool> }
pub struct CheckResult { pub name: String, pub size: Option<u64>, pub availability: Availability, pub resumable: Option<bool>, pub checksum: Option<Checksum> }
pub struct DownloadTarget { pub url: Url, pub headers: Vec<(String, String)>, pub cookies: Vec<(String, String)> }
pub enum Resolved { Ready(DownloadTarget), Wait { seconds: u32 }, Ask { text: String } }
#[async_trait] pub trait HostPlugin: Send + Sync {
    fn id(&self) -> &'static str;  fn handles(&self, url: &Url) -> bool;  fn rules(&self, host: &str) -> HostRules;
    async fn crawl(&self, cx: &PluginContext, url: &Url) -> Result<Vec<Url>, PluginError>;
    async fn check(&self, cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError>;
    async fn resolve(&self, cx: &PluginContext, url: &Url, answer: Option<String>) -> Result<Resolved, PluginError>; }
pub struct PluginContext { pub client: reqwest::Client, pub basic_auth: Option<(String, String)> }
pub struct Registry; impl Registry { pub fn with_builtin() -> Registry; pub fn find(&self, url: &Url) -> Option<Arc<dyn HostPlugin>>; }
pub struct DirectHttp;   // id "direct-http", handles http and https
```

- [ ] **Step 1:** Failing tests: `finds_urls_in_free_text` (`"see https://a.example/x.zip, and (http://b.example/y.rar)."` gives exactly those two, punctuation trimmed); `www_host_gets_https`; `dedupe_ignores_case_fragment_and_default_port`; `registry_has_no_plugin_for_ftp` (`find("ftp://h/f")` is `None`); `check_uses_head` (name from `Content-Disposition`, size, `Online`, `resumable Some(true)`); `check_falls_back_when_head_refused` (`head_allowed: false`: same result through a ranged GET, and the body is not downloaded: under 64 KiB transferred); `check_404_is_offline`; `check_html_is_web_page` (`content_type: "text/html"`); `crawl_finds_file_links_in_page` (page with `<a href>` to `a.zip`, `/rel/b.rar`, `page.html`, `mailto:`: returns the two absolute file URLs; "file" means the path ends in an extension from `FILE_EXTENSIONS` or the link has a `download` attribute); `checksum_read_from_fragment`; `direct_resolve_is_ready_with_same_url`.
- [ ] **Step 2:** Run; expect FAIL. **Step 3:** Implement. `links/checker.rs` exposes `Checker::new(parallel, per_host)` with `async fn check(&self, registry, url) -> CheckResult` enforcing both limits with semaphores; test `checker_respects_per_host_limit` (`max_parallel == 1` with `check_per_host 1`). **Step 4:** Run; expect PASS.
- [ ] **Step 5:** Wire `resolve` into the queue: before a transfer the scheduler calls `resolve`; `Wait` sets `LinkState::Waiting` and counts down once a second; `Ask` emits `Prompt(Plugin)` and sets `NeedsInput`. Test with a `#[cfg(test)]` plugin registered through `Registry::with(vec![..])`: `waiting_counts_down_then_downloads`, `ask_prompts_then_downloads_with_answer`.
- [ ] **Step 6:** Commit `feat(core): link finding, plugin seam, link checks`.

### Task 9: Link grabber, packagizer, filters

**Files:** `packaging/**`, modify `engine.rs`, `queue/actions.rs`; `crates/core/tests/grabber.rs`.

**Interfaces — Produces:**

```rust
pub fn package_name_for(file_name: &str) -> String;   // strips archive/part suffixes and extension, turns "._" runs into spaces
pub fn matches(c: &RuleConditions, link: &LinkInfo, source: &str) -> bool;    // all present conditions must hold; bad regex never matches
pub fn apply_packagizer(rules: &[PackagizerRule], link: &LinkInfo, source: &str) -> RuleActions;   // enabled rules in order, later rules fill only unset fields
pub fn is_filtered(rules: &[FilterRule], link: &LinkInfo, source: &str) -> bool;
// save_to and package_name accept placeholders: <host>, <package>, <ext>, <date:YYYY-MM-DD>
```

- [ ] **Step 1:** Failing tests:

```rust
#[test] fn groups_multipart_archives() { for n in ["movie.part1.rar","movie.part02.rar","movie.r00","movie.7z.001","movie.zip","Movie.rar"] { assert_eq!(package_name_for(n), "movie".., /* case kept from first link */); } }
#[test] fn plain_files_keep_their_stem() { assert_eq!(package_name_for("debian-13.iso"), "debian-13"); }
#[test] fn rule_sets_folder_by_extension() { /* extensions ["iso"], save_to "D:/iso/<host>" -> "D:/iso/example.org" */ }
#[test] fn filter_drops_by_size_and_host()  #[test] fn bad_regex_never_matches()  #[test] fn wildcard_matches_star_and_question()
async fn pasted_links_land_in_grabber_checked_and_grouped()  // 3 parts + 1 iso: 2 packages in ListKind::Grabber, all Online with sizes; Downloads empty
async fn duplicate_links_are_not_added_twice()               // same URL again, and one already in Downloads: no new links
async fn same_file_name_twice_in_package_gets_unique_names() // "a.zip" from two URLs -> "a.zip" and "a (2).zip"
async fn unsupported_scheme_is_shown_not_dropped()           // ftp:// link present with Availability::Unsupported; confirm leaves it in the grabber
async fn offline_links_stay_in_grabber_on_confirm()
async fn web_page_scan_adds_found_files()                    // WebPage link; scan_page -> page link removed, 2 file links added to its package
async fn download_anyway_treats_page_as_file()
async fn confirm_moves_to_downloads_and_merges_same_package()  // confirming into an existing package with same name and folder appends
async fn auto_add_skips_the_grabber()                        // settings.grabber.auto_add: links go to Downloads once checked Online
async fn request_overrides_beat_rules()                      // AddLinksRequest.save_to/package_name/priority win over packagizer
async fn auto_start_starts_engine()
async fn checksum_file_in_package_verifies_siblings()        // "files.sfv" + "a.bin": a.bin gets Checksum after the sfv finishes; wrong sfv -> Failed "checksum"
```

- [ ] **Step 2:** Run; expect FAIL. **Step 3:** Implement; `add_links` now runs find → dedupe → placeholder links in `Checking` → check → filter → packagizer → group. **Step 4:** Run `cargo test -p ferrofetch-core`; expect PASS (Task 7 tests that used the direct path now pass `auto_add` through a test helper `add_direct`).
- [ ] **Step 5:** Commit `feat(core): link grabber, packagizer and filters`.

### Task 10: Archive extraction

**Files:** `extract/**`, modify `queue/actions.rs`; `crates/core/tests/extract.rs` with fixtures built in the test where the format has a writer (zip, tar.*, 7z, split) and committed tiny fixtures under `crates/core/tests/fixtures/` for rar (plain, passworded `secret`, two-part), created once with an installed archiver and noted in `fixtures/README.md`.

**Interfaces — Produces:**

```rust
pub enum ArchiveKind { Zip, SevenZ, Rar, Tar, TarGz, TarBz2, TarXz, Gz, Bz2, Xz, Split }
pub struct ArchiveSet { pub kind: ArchiveKind, pub first: PathBuf, pub parts: Vec<PathBuf> }
pub fn detect_archives(files: &[PathBuf]) -> Vec<ArchiveSet>;         // one set per archive; all volumes in `parts`; incomplete sets are not returned
pub fn safe_join(root: &Path, entry: &str) -> Option<PathBuf>;        // None for absolute paths, drive letters, or anything leaving root
pub enum ExtractError { WrongPassword, NeedsPassword, Corrupt(String), Disk(String), Cancelled }
pub struct ExtractOutcome { pub files: Vec<PathBuf>, pub skipped_unsafe: Vec<String>, pub password_used: Option<String> }
pub async fn extract(set: &ArchiveSet, target: &Path, passwords: &[String], overwrite: bool,
    progress: impl Fn(u8) + Send + Sync, cancel: CancellationToken) -> Result<ExtractOutcome, ExtractError>;
```

- [ ] **Step 1:** Failing tests: `detects_sets` (`a.part1.rar`+`a.part2.rar` one Rar set; `b.7z.001`+`b.7z.002` one SevenZ set; `c.zip`; `d.tar.gz`; `e.bin.001`+`e.bin.002` Split; a missing middle part returns no set); `safe_join_blocks_escape` (`"..\\..\\evil.exe"`, `"/abs"`, `"C:\\x"` are `None`; `"dir/ok.txt"` is `Some`); one `extracts_<kind>` test per kind asserting file contents; `zip_slip_entry_is_skipped_and_reported`; `tries_password_list` (third password right: Ok, `password_used`); `no_password_fits_is_needs_password`; `overwrite_false_keeps_existing`; `split_files_are_joined`; engine-level: `package_extracts_when_all_links_finish` (ExtractState Extracting then Done, files exist), `subfolder_per_archive_target`, `delete_archives_after_success` (and not after failure), `needs_password_prompts_and_continues` (Prompt(ArchivePassword), answer `Password("secret")`: Done, and the password is appended to `settings.extraction.passwords`), `package_password_is_tried_first`, `extraction_disabled_per_package_and_globally`.
- [ ] **Step 2:** Run; expect FAIL. **Step 3:** Implement; blocking archive code runs in `spawn_blocking`; one extraction at a time (`EXTRACT_PARALLEL = 1`). Crates: `zip`, `sevenz-rust2`, `unrar`, `tar`, `flate2`, `bzip2`, `xz2` (builder may swap for an equivalent if one fails to build on Windows; note the swap in `THIRD-PARTY.md`). **Step 4:** Run `cargo test -p ferrofetch-core`; expect PASS.
- [ ] **Step 5:** Commit `feat(core): archive extraction`.

### Task 11: Tauri shell

**Files:** `crates/app/**` except `tray.rs`, `clipboard.rs`, `notify.rs`, `on_finish.rs` (Task 16).

**Interfaces — Produces:** one Tauri command per `Engine` method, snake_case, same argument names (`add_links`, `confirm`, `start`, `stop`, `set_paused`, `stop_after_current`, `force_start`, `stop_items`, `reset`, `retry`, `remove`, `set_enabled`, `set_priority`, `move_items`, `sort_list`, `update_package`, `update_link`, `merge_packages`, `split_to_new_package`, `update_settings`, `set_login`, `remove_login`, `answer_prompt`, `scan_page`, `download_anyway`, `snapshot`), plus shell commands `open_folder(path)`, `open_file(path)`, `pick_folder() -> Option<String>`, `read_text_file(path) -> String`, `app_info() -> { version, data_dir }`. Event name `EVENT_ENGINE = "engine"` carries `EngineEvent` as JSON. `tauri.conf.json`: `productName "Ferrofetch"`, identifier `net.urage.ferrofetch`, `app.withGlobalTauri true`, `build.frontendDist "../ui/dist"`, `devUrl "http://localhost:1420"`, `beforeDevCommand "trunk serve --port 1420"` and `beforeBuildCommand "trunk build --release"` with cwd `../ui`. Data dir: Tauri `app_data_dir()`; env `FERROFETCH_DATA_DIR` overrides it (used by end-to-end runs).

- [ ] **Step 1:** Failing test in `crates/app/src/commands/mod.rs`: `command_list_matches_engine` — a const `COMMAND_NAMES: &[&str]` equals the list above (keeps UI and shell in step; the UI imports the same const from `shared::requests::COMMAND_NAMES`, defined here in Task 11).
- [ ] **Step 2:** Implement: `state.rs` holds `Engine`; `events.rs` forwards `subscribe()` to `app.emit(EVENT_ENGINE, ..)`; `cli.rs` turns arguments that contain URLs into `add_links`; `tauri-plugin-single-instance` forwards a second launch's arguments and focuses the window; window close and `RunEvent::ExitRequested` call `engine.shutdown()` before exit. Generate placeholder icons with `cargo tauri icon` from an original SVG (`crates/app/icons/source.svg`: a simple down-arrow-into-tray mark; final art in Task 12).
- [ ] **Step 3:** Put a one-line `index.html` in `crates/ui/dist` if Task 12 has not run. Run `cargo test -p ferrofetch-app` and `cargo tauri build --debug --no-bundle`; expect PASS and an executable.
- [ ] **Step 4:** Launch it with `FERROFETCH_DATA_DIR` set to a temp folder, pass a test-server URL as argument, confirm `lists.sqlite` appears and the link is in it after exit (`sqlite3` or a small `cargo run -p ferrofetch-core --example dump`). 
- [ ] **Step 5:** Commit `feat(app): Tauri shell with commands and event stream`.

### Task 12: UI foundation

**Files:** `crates/shared/src/view/format.rs`; `crates/ui/**` except `tree_table/`, views' bodies, settings pages, dialogs (later tasks). **REQUIRED SUB-SKILL at the start of this task:** `frontend-design`, to set the visual direction (tokens in `styles/tokens.css`, dark and light, compact and comfortable density), then build to it.

**Interfaces — Produces:**

```rust
// shared::view::format
pub fn bytes(n: u64) -> String;      // 0 B, 1023 B, 1.0 KB, 1.5 MB, 2.34 GB (binary units, 3 significant digits above KB)
pub fn speed(bps: u64) -> String;    // "1.5 MB/s"; 0 -> ""
pub fn eta(secs: Option<u64>) -> String;   // "45s", "4m 05s", "2h 03m", "3d 04h"; None -> "∞"
pub fn percent(done: u64, total: Option<u64>) -> Option<u8>;
// ui::backend
#[async_trait(?Send)] pub trait Backend { async fn call(&self, cmd: &'static str, args: serde_json::Value) -> Result<serde_json::Value, String>;
    fn on_event(&self, f: Box<dyn Fn(EngineEvent)>); }
pub fn backend() -> Rc<dyn Backend>;   // TauriBackend when window.__TAURI__ exists, else MockBackend
// MockBackend: in-browser fake fed by fixtures.rs (5 packages, 40 links in every LinkState; `?links=10000` in the URL makes 10,000);
//   it applies commands to its own model and ticks progress every 250 ms, so the UI is fully clickable in a plain browser.
// ui::state
pub struct Lists { pub packages: RwSignal<IndexMap<PackageId, RwSignal<PackageInfo>>>, pub links: RwSignal<HashMap<LinkId, RwSignal<LinkInfo>>>, pub order: RwSignal<Vec<PackageId>> /* per ListKind */ }
// Progress events update only the affected link signals. i18n: `t(Key) -> &'static str`; `Key` is an enum, en.rs and de.rs each match every variant (compile error if one is missing).
```

- [ ] **Step 1:** Failing tests in `shared/src/view/format.rs` for every example value above. Run `cargo test -p ferrofetch-shared`; FAIL, implement, PASS.
- [ ] **Step 2:** Build the app frame: toolbar (start, pause, stop, stop-after-current toggle, add links, clipboard-watch toggle, search box, speed-limit toggle with value, theme toggle), tabs (Downloads, Link Grabber with count badge, Settings), status bar (total speed, `speed_graph` over `GRAPH_SECONDS = 60` drawn on a canvas, running/queued counts, bytes left, ETA), prompt host for `EngineEvent::Prompt`. Theme, language and density come from `Settings.appearance` and apply without reload.
- [ ] **Step 3:** Verify: `trunk serve --port 1420` in `crates/ui`; open `http://localhost:1420` in the browser pane; screenshot dark and light, English and German, both densities; toolbar buttons change `RunState` in the mock and the UI reflects it; the graph moves; no console errors. Stop the server.
- [ ] **Step 4:** Regenerate app icons from the final original mark. Commit `feat(ui): app frame, backend bridge, themes, languages`.

### Task 13: Tree table and Downloads view

**Files:** `crates/shared/src/view/{rows.rs, sort.rs, selection.rs, window.rs}`; `ui/src/components/{tree_table/**, context_menu.rs, properties.rs, dialogs/confirm.rs}`, `views/downloads.rs`, `state/ui_prefs.rs`.

**Interfaces — Produces:**

```rust
pub enum RowRef { Package(PackageId), Link(LinkId) }
pub fn flatten(order: &[PackageId], pkgs: &HashMap<PackageId, PackageInfo>, expanded: &HashSet<PackageId>, visible: &dyn Fn(LinkId) -> bool) -> Vec<RowRef>;
pub struct Window { pub first: usize, pub last: usize, pub pad_top: f64, pub pad_bottom: f64 }
pub fn visible_window(scroll_top: f64, viewport_h: f64, row_h: f64, total: usize, overscan: usize) -> Window;
pub enum Column { Name, Size, Host, Status, Speed, Eta, Loaded, Connections, Priority, SaveTo, Added, Finished, Comment }
pub fn compare_links(a: &LinkInfo, b: &LinkInfo, col: Column) -> Ordering;  pub fn compare_packages(..);   // package values are roll-ups
pub struct SelectionModel; impl SelectionModel { pub fn click(&mut self, rows: &[RowRef], idx: usize, ctrl: bool, shift: bool);
    pub fn select_all(&mut self, rows: &[RowRef]); pub fn move_cursor(&mut self, rows: &[RowRef], delta: isize, shift: bool);
    pub fn to_selection(&self) -> Selection; }       // a selected package does not also list its links
pub fn package_rollup(p: &PackageInfo, links: &[&LinkInfo]) -> Rollup;   // size, loaded, speed, eta, percent, status text key, hosts
pub fn matches_search(link: &LinkInfo, pkg: &PackageInfo, needle: &str) -> bool;   // case-insensitive on name, host, url, comment
```

- [ ] **Step 1:** Failing tests for each: `flatten_hides_collapsed_and_filtered`; `window_math` (`scroll 0, h 300, row 30, total 10_000, overscan 5` gives `first 0, last 14`; scrolled to the end, `last == 9_999` and `pad_bottom == 0`); `shift_click_selects_range`; `ctrl_click_toggles`; `selecting_package_omits_its_links`; `sort_by_each_column` (unknown size sorts last ascending); `rollup_sums_and_picks_status`; `search_matches_fields`. Run `cargo test -p ferrofetch-shared`; FAIL, implement, PASS.
- [ ] **Step 2:** Build `tree_table`: virtualised rows (`OVERSCAN_ROWS = 8`), sticky header with click-to-sort (calls `sort_list`), drag-to-resize, column chooser menu, drag-reorder columns; widths, order, hidden columns and expanded packages persist in `localStorage` through `ui_prefs.rs`. Row drag-and-drop reorders (calls `move_items`). Keys: Up/Down/Shift+arrows, Left/Right collapse/expand, Ctrl+A, Delete (confirm dialog with "also delete files" checkbox), Enter opens the folder, Ctrl+V opens Add Links with the clipboard text, F2 renames inline.
- [ ] **Step 3:** Downloads view: context menu with Start (force), Stop, Enable/Disable, Priority submenu (five levels), Move to top/up/down/bottom, Open file, Open folder, Rename, Reset, Retry, Copy URL, Merge into new package, Move to new package, Remove (list only / with files), Remove finished, Remove failed, Remove disabled. Properties panel (collapsible; edits name, save-to with folder picker, archive password, comment, priority, auto-extract) calling `update_package`/`update_link`. Search box filters rows.
- [ ] **Step 4:** Verify in the browser pane against the mock: screenshot the list, a multi-selection, the context menu, the column chooser, the properties panel, inline rename, the delete confirm; exercise every menu entry and key and confirm the mock model changed; open `?links=10000` and confirm scrolling stays smooth (`performance.now()` frame gaps while scrolling: 95th percentile under 32 ms) and DOM row count stays under 100. No console errors.
- [ ] **Step 5:** Commit `feat(ui): tree table and downloads view`.

### Task 14: Link Grabber view and dialogs

**Files:** `crates/shared/src/view/filters.rs`; `ui/src/views/grabber.rs`, `components/dialogs/{add_links.rs, file_exists.rs, password.rs}`.

**Interfaces — Produces:**

```rust
pub enum FileType { Archive, Video, Audio, Image, Document, Executable, DiskImage, Other }
pub fn file_type(name: &str) -> FileType;
pub struct QuickFilters { pub hosts: Vec<(String, usize, bool)>, pub types: Vec<(FileType, usize, bool)>, pub availability: Vec<(Availability, usize, bool)> }
pub fn build_quick_filters(links: &[&LinkInfo], off: &FilterOff) -> QuickFilters;   pub fn passes(link: &LinkInfo, off: &FilterOff) -> bool;
```

- [ ] **Step 1:** Failing tests: `file_types_by_extension` (`.part1.rar` Archive, `.mkv` Video, `.iso` DiskImage, no extension Other); `quick_filters_count_and_hide`. Run; FAIL, implement, PASS.
- [ ] **Step 2:** Grabber view: the same `tree_table` on `ListKind::Grabber`; side panel of quick filters with counts and checkboxes; buttons "Start all", "Add all", "Add selected", "Clear list"; context menu adds Add to downloads, Add and start, Check again, Scan page for links and Download anyway (shown on `WebPage` links), Set save folder, Set password, Remove offline, Remove duplicates' leftovers. Availability shown as an icon plus text.
- [ ] **Step 3:** Add Links dialog (toolbar button, Ctrl+V, dropping text or a `.txt` file on the window): text area with a live "N links found" count, save-to with folder picker and recent folders, package name, archive password, priority, auto-extract, auto-start. File-exists prompt (Overwrite / Skip / Rename, "apply to all in this session") and archive-password prompt wired to `answer_prompt`; plugin `Ask` prompt as a text field.
- [ ] **Step 4:** Verify in the browser pane against the mock: screenshots of the grabber with filters applied, the dialog, each prompt; add links through the dialog and by Ctrl+V and drop; confirm selected and all; toggle every filter group. No console errors.
- [ ] **Step 5:** Commit `feat(ui): link grabber view and dialogs`.

### Task 15: Settings

**Files:** `ui/src/views/settings/**`, `components/form/**`; `crates/shared/src/settings.rs` (add the key listing).

**Interfaces — Produces:** `pub fn all_keys(s: &Settings) -> Vec<SettingEntry>` with `SettingEntry { key: String /* "general.max_downloads" */, value: serde_json::Value, default: serde_json::Value }` and `pub fn set_key(s: &mut Settings, key: &str, value: serde_json::Value) -> Result<(), String>`.

- [ ] **Step 1:** Failing tests: `all_keys_covers_every_scalar_field` (count equals the number of leaf fields outside rule lists; includes `"general.max_downloads"` and `"tray.close_to_tray"`); `set_key_round_trips`; `set_key_rejects_wrong_type`. Run; FAIL, implement over `serde_json::to_value(settings)`, PASS.
- [ ] **Step 2:** Build the pages; each control saves on change through `update_settings` (debounced `SETTINGS_SAVE_DEBOUNCE_MS = 400`):
  - General: download folder, max downloads, max per host, max chunks, speed limit + enable, file-exists policy, start downloads on launch, max retries, when-finished action.
  - Connections: proxy list (add, edit, remove, reorder, enable; password field goes to the secret store), timeouts, user agent.
  - Link Grabber: clipboard watch, auto-add, parallel checks, checks per host.
  - Packagizer: rule list (add, edit, duplicate, remove, reorder, enable) with `rule_editor` for conditions and actions, and a "test against a URL/file name" box showing the resulting actions.
  - Filters: same editor, conditions only.
  - Extraction: enable, target, overwrite, delete archives, password list editor.
  - Logins: host, user, password (write-only), remove.
  - Appearance: theme, language, density.
  - Tray and notifications: close to tray, notify finished, notify failed.
  - All settings: searchable table of `all_keys`, inline edit, "changed from default" marker, reset-to-default per row.
- [ ] **Step 3:** Verify in the browser pane: screenshot every page in dark and light and in both languages (40 screenshots); change every control once and confirm the mock received the new `Settings`; check that German strings fit without clipping. No console errors.
- [ ] **Step 4:** Commit `feat(ui): settings`.

### Task 16: Tray, clipboard, notifications, when-finished

**Files:** `crates/app/src/{tray.rs, clipboard.rs, notify.rs, on_finish.rs}`, `ui/src/components/dialogs/countdown.rs`.

**Interfaces — Produces:** shell commands `cancel_on_finish()`; event `EVENT_COUNTDOWN = "countdown"` with `{ action: OnFinish, seconds_left: u32 }`; `ON_FINISH_COUNTDOWN_SECS = 60`; `CLIPBOARD_POLL_MS = 800`.

- [ ] **Step 1:** Failing unit tests: `clipboard_text_is_forwarded_once` (`ClipboardWatch::on_text` with the same text twice calls the sink once; text without URLs never); `on_finish_decision` (`decide(OnFinish::Shutdown, Notice::AllFinished)` is `Some(Countdown)`; `Nothing` is `None`); `tray_menu_ids_are_unique`.
- [ ] **Step 2:** Implement: tray icon with menu (Show/Hide, Start, Pause, Stop, Speed limit on/off, Quit) and tooltip showing total speed; close-to-tray honours `tray.close_to_tray`; clipboard watcher on when `grabber.clipboard_watch`, polling through `tauri-plugin-clipboard-manager`; notifications through `tauri-plugin-notification` for `Notice::PackageFinished` / `PackageFailed` per settings; when-finished: Quit exits after `shutdown()`, Sleep and Shutdown show the countdown dialog then run `rundll32 powrprof.dll,SetSuspendState 0,1,0` / `shutdown /s /t 0`. Tests never run those commands: the executor is a trait with a recording fake.
- [ ] **Step 3:** Run `cargo test -p ferrofetch-app`; expect PASS. `cargo tauri build --debug --no-bundle`; expect success.
- [ ] **Step 4:** Commit `feat(app): tray, clipboard watch, notifications, when-finished`.

### Task 17: End-to-end check on the real app

**Files:** `README.md`, `docs/testing/2026-12-e2e.md` (what was run, with screenshot file names under `docs/testing/shots/`).

- [ ] **Step 1:** Start `ferrofetch-testserver --port 8765 --dir <temp folder>` with: three 50 MB files, a three-part rar set, a passworded zip, an `.sfv` with one wrong line, an HTML page linking two files, a no-range file. Build and start the real app with `FERROFETCH_DATA_DIR` on a temp folder.
- [ ] **Step 2:** Drive the window and screenshot each: paste links, grabber grouping and filters, page scan, confirm, running downloads with graph, pause, speed limit, stop and start (resume), priority and reorder, file-exists prompt, checksum failure with reason, extraction with password prompt, extraction done, properties, every settings page, both themes, both languages, tray menu, a finished notification, the when-finished countdown (cancelled).
- [ ] **Step 3:** Kill the app process mid-download; start it again; confirm the lists are intact and the download completes with a file byte-identical to the source (`Get-FileHash`).
- [ ] **Step 4:** Load 10,000 links (generated list against the test server, engine stopped) and confirm the window stays responsive while scrolling and that memory stays reasonable (record the number).
- [ ] **Step 5:** Run `cargo test --workspace --exclude ferrofetch-ui`, `cargo clippy --workspace --exclude ferrofetch-ui -- -D warnings`, `cargo clippy -p ferrofetch-ui --target wasm32-unknown-unknown -- -D warnings`; expect clean.
- [ ] **Step 6:** Write `README.md` (what it is, what it does not do yet, how to build and run, licence). Fix anything found, re-run the affected checks, record results plainly including anything not covered. Stop the test server. Commit `docs: end-to-end results and readme`.

---

## Self-review notes

- Spec coverage: grabber (8, 9, 14), download list actions (7, 13), transfers (2–5), limits and pause (4, 7), network settings and logins (6, 7, 15), extraction (10), storage (6, 7), plugin seam and web pages (8, 9), events (7), shell (11, 16), UI (12–15), testing (every task, 17). Non-goals are untouched.
- "Paused" is global only, per the spec; `LinkState` has no paused variant.
- `LinkState::Offline` and `Availability::Offline` both exist on purpose: the first is a link in the download list found offline at start, the second is the grabber's check result.
