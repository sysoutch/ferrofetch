# Ferrofetch Video Sites Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A link to a video page or playlist on a host the user listed becomes a Link Grabber package with one entry per part (video, audio, subtitles, thumbnail, description), and each entry downloads through yt-dlp, a separate program the user adds, with the normal progress, pause, stop and resume. Off until the user switches it on.

**Architecture:** `shared` gets the settings group `video`, the part marker in a link's fragment and the "Subtitles" file type. `core` gets a transfer kind that runs an external program (`transfer/tool/`), one more plugin answer `Resolved::Tool(ToolJob)`, the plugin `tool_media` (`plugins/tool_media/`), expansion of a page link at intake in the grabber, and `tools/` (find, version, download-and-verify of the tool). `app` exposes four shell commands. `ui` gets the settings page "Video sites" and the mock's answers. Tests run against a fake tool (a test-only binary of `core`) and the local test server; nothing in any test starts the real yt-dlp or reaches the internet.

**Tech Stack:** as the project (Rust 1.97, tokio, reqwest, serde, Tauri 2, Leptos 0.8 CSR, Trunk). New: `process-wrap` (tokio feature; Windows job object, Unix process group) for ending a process tree; `sha2` and `hex` are already in `core`. Add dependencies with `cargo add` at their current release.

**Spec:** `docs/superpowers/specs/2026-12-14-video-sites-design.md` (binding). Project rules: `docs/superpowers/specs/2026-12-13-engine-and-app-design.md`, `docs/superpowers/plans/2026-12-13-engine-and-app.md`.

## Global Constraints

From the plan that built the project, verbatim where they apply:

- Original code, name ("Ferrofetch"), icons and look. Nothing copied from JDownloader.
- `core` never depends on `tauri` or `leptos`. `ui` talks to Tauri only inside `ui/src/backend/`.
- One job per file, folders by area, named constants (no magic numbers), comments say why.
- Windows only is built and tested. No platform-specific code outside `app` and `core/src/storage/secrets.rs`. (This plan adds exactly one more place: `core/src/transfer/tool/process.rs`.)
- Progress goes to the UI as `EngineEvent::Progress` batches every `PROGRESS_INTERVAL_MS = 250`; never a full list.
- UI strings exist in English and German; no literal user-facing text in components.
- Workspace `default-members` excludes `crates/ui` (it builds for `wasm32-unknown-unknown` through Trunk).
- Commit after every task. Never push.
- Every task is tracked in Taskitty (`taskitty.json` workspace): start before the first edit, finish with what was verified.

The engine's invariants (they hold in the code today; every task keeps them):

- No blocking or network work on the actor (`queue/actor.rs` and the `impl Actor` files): starting a program, reading its output, listing or deleting folders and hashing happen in spawned tasks or `spawn_blocking` and report back as `Internal` messages.
- The store is never called from the actor; changes reach it only through `touch_link` / `touch_package` / `forget_link` and `Persist`.
- `Finished` is entered only through `settle` (by way of `link_finished`).
- A run's report carries its `run` number; a late report of a cancelled run changes nothing.
- A plugin is outside code: every name it returns goes through `sanitize_file_name` before it is a link name.

From the video-sites design:

- Nothing runs the tool unless `video.enabled` is true. No test, build step or default setting starts the real yt-dlp or opens an internet connection.
- A program is started only from a full path the user configured or the app downloaded and verified; never by bare name, never from the current folder; without a shell; arguments as a list; the URL after `--`.
- No site-specific extraction code, no copy of yt-dlp or ffmpeg in the repository. README and app texts say "video sites through yt-dlp" and name no site. (The only host names in the code are `DEFAULT_VIDEO_HOSTS`, the pre-filled list the user approved.)
- Non-goals stay out: sign-in and cookies, live streams, fetching ffmpeg, automatic updates.
- `crates/app/tauri.conf.json` (CSP) and `crates/app/capabilities/` do not change.

## Review Focus

1. Arguments: every start of the tool passes a list, with `--ignore-config` first and `--`, then the URL, as the last two items; a link, title or language that begins with `-` can never be read as an option. (Task 1 `media_part` language rule, Task 4 `download_args` / `query_args` tests, fake tool exits 2 on an unknown option)
2. Names from the tool's JSON (`..\..\evil`, `CON`, 300 characters) end as one safe file name inside the package folder; the final path is built with `extract::safe_join` and a refusal fails the link. (Task 2 `final_path`, Task 5 `evil_title_stays_in_the_package_folder`)
3. The tool path: `video.tool_path` must be a full path (validity rule), `run_tool` and `tool_version` refuse anything else, `find_on_path` skips relative `PATH` entries and the current folder. (Tasks 1, 2, 6)
4. Feature off: no process is started by crawl, check, resolve, version or a queued part link; such a link fails with a reason instead of being fetched as a web page. (Tasks 4, 5, 6)
5. A hanging tool: crawl and check end after `TOOL_QUERY_SECS`, a download after `TOOL_STALL_SECS` without output; the whole process tree is gone afterwards and the slot is free. (Tasks 2, 4)
6. Stop, pause, remove and app exit leave no tool process behind (children included); remove and reset leave no work folder. (Tasks 2, 3, 8)
7. A downloaded tool that fails its SHA-256 check is never written under its final name and never run. (Task 6)

---

## File Map

```
crates/shared/src/
  settings.rs  settings/{keys.rs, validate.rs}        (group `video`)
  links/{media_part.rs (new), dedupe.rs, mod.rs}  view/{filters.rs, video_page.rs (new)}  requests.rs
crates/core/
  Cargo.toml  src/bin/faketool.rs (new, test-only)  src/constants.rs  src/lib.rs
  src/transfer/tool/{mod.rs, progress.rs, failure.rs, output.rs, process.rs}  (new)   src/transfer/{mod.rs, download.rs}
  src/plugins/{host_plugin.rs, registry.rs, direct_http.rs, mod.rs}
  src/plugins/tool_media/{mod.rs, args.rs, meta.rs, query.rs}  (new)
  src/queue/{transfer.rs, actor.rs, control.rs, config.rs, relocate.rs, grabber.rs, checks.rs, scan.rs, mod.rs, progress.rs}
  src/tools/{mod.rs, locate.rs, version.rs, install.rs}  (new)
  tests/{tool.rs, media.rs, tools.rs}  (new)
crates/app/src/commands/{mod.rs, system.rs, video.rs (new)}
crates/ui/src/
  views/settings/{mod.rs, video.rs (new)}  state/prefs.rs  i18n/{mod.rs, en.rs, de.rs}
  backend/{commands.rs, mock/{model.rs, grabber.rs, fixtures.rs, mod.rs}}  components/quick_filters.rs
README.md  docs/testing/2026-12-e2e.md
```

---

### Task 1: Shared: settings group, part marker, file type

**Files:** `crates/shared/src/settings.rs`, `settings/keys.rs`, `settings/validate.rs`, `links/media_part.rs` (new), `links/dedupe.rs`, `links/mod.rs`, `view/filters.rs`; so the UI still compiles: `crates/ui/src/i18n/{mod.rs, en.rs, de.rs}` and `components/quick_filters.rs` (one `Key::TypeSubtitles`, "Subtitles" / "Untertitel").

**Interfaces — Produces:**

```rust
// settings.rs (same derives and serde attributes as the neighbouring types; every struct `#[serde(default)]`)
pub enum VideoQuality { Best /*default*/, UpTo1080, UpTo720 }   // + `ALL`, like `Theme::ALL`
pub struct VideoParts { pub video: bool /*true*/, pub audio: bool, pub subtitles: bool, pub thumbnail: bool, pub description: bool } // others false
pub struct VideoSettings { pub enabled: bool /*false*/, pub tool_path: String /*""*/, pub ffmpeg_path: String /*""*/,
    pub hosts: Vec<String> /*DEFAULT_VIDEO_HOSTS*/, pub quality: VideoQuality, pub parts: VideoParts,
    pub subtitle_languages: Vec<String> /*["en"]*/ }
pub const DEFAULT_VIDEO_HOSTS: &[&str] = &["youtube.com", "youtu.be", "vimeo.com", "dailymotion.com"];
// Settings gains `pub video: VideoSettings`
// validate.rs
pub const MAX_VIDEO_HOSTS: usize = 200;   pub const MAX_SUBTITLE_LANGUAGES: usize = 20;
pub fn check_program_path(text: &str) -> Result<(), SettingProblem>;   // "" is Ok (not set); else the full-path rule of `check_folder`, or a path starting with one `/`; no control characters
pub fn check_video_host(host: &str) -> Result<(), SettingProblem>;     // `check_proxy_host` plus: no `/`, `:`, `@`, `?`, `#`; not starting with `-` or `.`
pub fn check_subtitle_language(code: &str) -> Result<(), SettingProblem>;  // ^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8}){0,2}$
// new SettingProblem variants: NotFullFilePath ("The program must be a full path, such as C:\Tools\yt-dlp.exe."),
//   NotHostName ("Enter a host name only, such as video.example, without https:// or a path."), NotLanguageCode ("Enter a language code such as en or pt-BR.")
// links/media_part.rs
pub const PART_FRAGMENT_PREFIX: &str = "ferrofetch-part=";
pub enum MediaPart { Video, Audio, Subtitles(String), Thumbnail, Description }       // Clone, Debug, PartialEq, Eq
pub fn media_part(url: &Url) -> Option<MediaPart>;        // fragment "ferrofetch-part=video|audio|subtitles:<lang>|thumbnail|description"; a language failing `check_subtitle_language` is None
pub fn with_media_part(url: &Url, part: &MediaPart) -> Url;   // replaces any fragment
pub fn has_media_part(url: &str) -> bool;                 // cheap text test: contains "#ferrofetch-part="
pub fn host_listed(host: &str, hosts: &[String]) -> bool; // equal, or a subdomain of an entry; ASCII case ignored; empty host or entry never matches
// view/filters.rs: `FileType::Subtitles` after `Audio` (in `ALL` too): srt, vtt, ass, ssa, sub, ttml, srv3, lrc. "description" joins DOCUMENT.
```

`check_text` routes `video.tool_path` and `video.ffmpeg_path` to `check_program_path`; `choices("video.quality")` lists `VideoQuality::ALL`; `NOT_SINGLE_VALUES` gains `video.hosts` and `video.subtitle_languages`. `normalize_settings`: both paths emptied when not valid; hosts trimmed, lower-cased, invalid ones dropped, duplicates dropped, cut to `MAX_VIDEO_HOSTS`; languages the same with `MAX_SUBTITLE_LANGUAGES`. `normalize_for_dedupe` keeps the fragment when `media_part(u)` is `Some` (the parts of one video are different downloads), and drops it otherwise as now.

- [ ] **Step 1:** Write failing tests (in the files' own `#[cfg(test)]` modules):

```rust
#[test] fn video_defaults() { let v = Settings::default().video; assert!(!v.enabled && v.tool_path.is_empty() && v.ffmpeg_path.is_empty());
    assert_eq!(v.hosts, DEFAULT_VIDEO_HOSTS); assert_eq!(v.quality, VideoQuality::Best);
    assert_eq!(v.parts, VideoParts { video: true, audio: false, subtitles: false, thumbnail: false, description: false }); assert_eq!(v.subtitle_languages, ["en"]); }
#[test] fn old_settings_files_load_without_the_group() { let s: Settings = serde_json::from_str("{}").unwrap(); assert_eq!(s.video, VideoSettings::default()); }
// keys.rs: SCALAR_FIELDS grows by 9 (video.enabled, .tool_path, .ffmpeg_path, .quality, .parts.video/.audio/.subtitles/.thumbnail/.description);
//   `all_keys_covers_every_scalar_field` also asserts "video.parts.audio" is a key and nothing starts with "video.hosts" or "video.subtitle_languages"
#[test] fn program_paths_must_be_full() { for ok in ["", "C:\\Tools\\yt-dlp.exe", "d:/t/yt-dlp.exe", "\\\\nas\\t\\yt-dlp.exe", "/usr/bin/yt-dlp"] { assert!(check_program_path(ok).is_ok(), "{ok}"); }
    for bad in ["yt-dlp", "yt-dlp.exe", ".\\yt-dlp.exe", "tools\\yt-dlp.exe", "C:yt-dlp.exe", "C:\\a\nb"] { assert!(check_program_path(bad).is_err(), "{bad}"); }
    assert!(set_key(&mut Settings::default(), "video.tool_path", json!("yt-dlp.exe")).is_err()); }
#[test] fn video_hosts_are_host_names_only() { for ok in ["video.example", "127.0.0.1", "a-b.example"] { assert!(check_video_host(ok).is_ok()); }
    for bad in ["", "https://video.example", "video.example/watch", "a b", "-x.example", "video.example:8080", ".example"] { assert!(check_video_host(bad).is_err(), "{bad}"); } }
#[test] fn subtitle_languages_are_codes() { for ok in ["en", "de", "pt-BR", "zh-Hans"] { assert!(check_subtitle_language(ok).is_ok()); }
    for bad in ["", "e", "--exec=x", "-en", "en,de", "en de", "en;rm", "english"] { assert!(check_subtitle_language(bad).is_err(), "{bad}"); } }
#[test] fn normalize_cleans_the_video_group() { /* tool_path "yt-dlp" -> ""; hosts [" Video.Example ", "video.example", "https://x", ""] -> ["video.example"]; 300 hosts -> 200; languages ["en", "EN,de", "en"] -> ["en"] */ }
#[test] fn part_marker_round_trips() { let u = Url::parse("https://video.example/watch?v=1#t=30").unwrap();
    for p in [MediaPart::Video, MediaPart::Audio, MediaPart::Subtitles("pt-BR".into()), MediaPart::Thumbnail, MediaPart::Description] {
        let marked = with_media_part(&u, &p); assert_eq!(media_part(&marked), Some(p)); assert!(has_media_part(marked.as_str())); }
    assert_eq!(with_media_part(&u, &MediaPart::Subtitles("de".into())).as_str(), "https://video.example/watch?v=1#ferrofetch-part=subtitles:de");
    for bad in ["#ferrofetch-part=", "#ferrofetch-part=movie", "#ferrofetch-part=subtitles:", "#ferrofetch-part=subtitles:--exec=x", "#t=30", ""] {
        assert_eq!(media_part(&Url::parse(&format!("https://video.example/w{bad}")).unwrap()), None, "{bad}"); } }
#[test] fn hosts_match_with_subdomains() { let list = vec!["video.example".to_string()];
    for yes in ["video.example", "www.video.example", "M.Video.Example"] { assert!(host_listed(yes, &list)); }
    for no in ["notvideo.example", "video.example.evil.test", "example", ""] { assert!(!host_listed(no, &list), "{no}"); } }
#[test] fn parts_of_one_video_are_different_links() { /* dedupe keys of ...#ferrofetch-part=video and =audio differ; ...#md5=abc and no fragment are still equal */ }
#[test] fn subtitle_files_are_their_own_type() { assert_eq!(file_type("Clip.en.vtt"), FileType::Subtitles); assert_eq!(file_type("Clip.srt"), FileType::Subtitles);
    assert_eq!(file_type("Clip.m4a"), FileType::Audio); assert_eq!(file_type("Clip.description"), FileType::Document); assert_eq!(FileType::ALL.len(), 9); }
```

- [ ] **Step 2:** Run `cargo test -p ferrofetch-shared`; expect compile failure.
- [ ] **Step 3:** Implement. Add `Key::TypeSubtitles` and its arm in `quick_filters.rs::type_label`.
- [ ] **Step 4:** Run `cargo test -p ferrofetch-shared`; expect PASS. Run `cargo build` and `cargo clippy -p ferrofetch-ui --target wasm32-unknown-unknown -- -D warnings`; expect success.
- [ ] **Step 5:** Commit `feat(shared): video settings, part marker, subtitles file type`.

### Task 2: The fake tool, and running a program as a transfer

**Files:** `crates/core/Cargo.toml`, `src/bin/faketool.rs` (new), `src/transfer/tool/{mod.rs, progress.rs, failure.rs, output.rs, process.rs}` (new), `src/transfer/{mod.rs, download.rs}`, `src/queue/progress.rs`, `src/constants.rs`, `src/lib.rs`, `tests/tool.rs` (new).

**The fake tool** (`ferrofetch-faketool`; `[[bin]]` with `required-features = ["test-util"]`, so no ordinary build has it; `std` and `serde_json` only). Tests reach it as `PathBuf::from(env!("CARGO_BIN_EXE_ferrofetch-faketool"))`. It never opens a network connection; what it does depends only on its arguments and the URL, which is the argument after `--`:

- Any argument before `--` that starts with `-` and is not in the lists below: prints `fake tool: unknown option <arg>` to stderr, exit code 2. No `--`: exit code 2.
- If the URL's query has `log=<path>` (percent-encoded), it appends one JSON line `{"args":[...],"resumed_from":<bytes or null>}` to that file before anything else.
- `--version` (alone): prints `2026.01.01-fake`, exit 0.
- **Query** (`--dump-single-json` present; also accepted: `--flat-playlist`, `--no-warnings`, `--ignore-config`): prints one JSON document by the URL's path and exits 0:
  - `/watch/<id>`: `{"_type":"video","id":"<id>","title":"Clip <id>","webpage_url":"<url without query and fragment>","ext":"mp4","filesize_approx":1048576,"subtitles":{"en":[{}],"de":[{}]}}`
  - `/list/<n>`: `{"_type":"playlist","title":"List <n>","entries":[{"_type":"url","id":"v1","title":"Clip v1","url":"<origin>/watch/v1"}, … n entries]}`
  - `/evil`: a video whose title is `..\..\evil`; `/dash`: a video titled `-rf`; `/live`: a video with `"is_live":true`
  - `/gone`: stderr `ERROR: [fake] gone: Video unavailable`, exit 1; `/garbage`: prints `not json`, exit 0; `/hang`: sleeps for ever.
- **Download** (no `--dump-single-json`). Accepted options: `--ignore-config`, `--no-playlist`, `--newline`, `--no-warnings`, `--progress-template <t>`, `-P <dir>`, `-o <template>`, `--limit-rate <n>`, `--ffmpeg-location <path>`, `-f <format>`, `-x`, `--skip-download`, `--write-subs`, `--write-auto-subs`, `--sub-langs <l>`, `--write-thumbnail`, `--write-description`. `-P`, `-o` and `--progress-template` are required (else exit 2). The stem is `-o` up to `.%(ext)s`.
  - With `--skip-download`: writes `<dir>/<stem>.description` (`--write-description`), `<stem>.jpg` (`--write-thumbnail`) or `<stem>.<lang>.vtt` (`--write-subs`), 64 bytes each, exit 0.
  - Otherwise the extension is `m4a` when `-f` starts with `ba`, else `mp4`. If `-f` contains `+` and there is no `--ffmpeg-location`: stderr `ERROR: You have requested merging of multiple formats but ffmpeg is not installed`, exit 1. With `+` and ffmpeg it writes two files one after the other (`<stem>.f1.mp4`, `<stem>.f2.m4a`, each `size`), so the progress count starts again from zero, then writes `<stem>.mp4` and deletes both.
  - Query parameters: `size` (bytes, default 262144), `steps` (default 8), `step_ms` (default 50). It writes `<dir>/<stem>.<ext>.part` in `steps` equal steps, starting at the length a `.part` already has (`resumed_from`), sleeping `step_ms` between steps and printing after each step the progress template with its leading `download:` removed and `%(progress.downloaded_bytes)s`, `%(progress.total_bytes)s`, `%(progress.total_bytes_estimate)s` replaced by the bytes written, `size`, and `NA`; then renames `.part` to `<stem>.<ext>` and exits 0.
  - `fail=403`: after half the steps, stderr `ERROR: unable to download video data: HTTP Error 403: Forbidden`, exit 1. `exit_at=<bytes>`: once that many bytes are written, stderr `ERROR: Connection reset by peer`, exit 1, `.part` kept; a later run without the parameter in effect (the `.part` is already longer) completes. `hang=1`: after the first step sleeps for ever. `child=1`: before writing, starts itself with `--fake-child <dir>`, a process that appends a line to `<dir>/heartbeat.txt` every 50 ms for ever.

**Interfaces — Produces:**

```rust
// transfer/download.rs: one provided method on the existing trait (no implementor has to change)
pub trait ProgressSink { /* add, set_total, set_connections as now */ fn set_loaded(&self, _bytes: u64) {} }
// queue/progress.rs: `LinkProgress` implements `set_loaded` (stores the count, marks the attempt as reported)
// constants.rs
pub const TOOL_WORK_PREFIX: &str = ".ferrofetch-tool-";   // work folder of one link inside its package folder
pub const TOOL_STEM: &str = "media";                      // what the tool is told to name its output, inside the work folder
pub const TOOL_PARTIAL_SUFFIXES: &[&str] = &[".part", ".ytdl", ".temp"];
pub const TOOL_STALL_SECS: u64 = 120;                     // no output line for this long: the tool is ended
pub const TOOL_STDERR_LINES: usize = 20;                  // kept for the failure reason
pub const MAX_TOOL_MESSAGE_CHARS: usize = 300;
// transfer/tool/progress.rs
pub const PROGRESS_PREFIX: &str = "ferrofetch|";
pub const PROGRESS_TEMPLATE: &str = "download:ferrofetch|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s";
pub struct ToolProgress { pub downloaded: u64, pub total: Option<u64> }       // total: the exact one, else the estimate
pub fn parse_progress(line: &str) -> Option<ToolProgress>;
#[derive(Default)] pub struct Tally;  impl Tally { pub fn feed(&mut self, p: ToolProgress) -> (u64, Option<u64>); }   // sums over the files one run downloads
// transfer/tool/failure.rs
pub fn classify_failure(exit_code: Option<i32>, stderr_tail: &[String]) -> TransferError;
// transfer/tool/output.rs
pub fn tool_work_dir(target: &Path, link: LinkId) -> PathBuf;         // "<target's folder>/.ferrofetch-tool-<id>"
pub fn pick_output(files: &[(String, u64)]) -> Option<String>;        // names starting "media." without a partial suffix; the largest, ties by name
pub fn final_name(link_name: &str, produced: &str) -> String;         // link name, with its last extension replaced by the produced file's when they differ
pub fn final_path(target: &Path, produced: &str) -> Option<PathBuf>;  // extract::safe_join(target's folder, &final_name(..)); then `next_free_name` if taken
// transfer/tool/process.rs: the only platform-specific file
pub struct TreeChild;   // owns the process and everything it starts
pub fn spawn_tree(program: &Path, args: &[String], cwd: &Path) -> std::io::Result<TreeChild>;   // no shell, stdin null, stdout and stderr piped, no console window on Windows
impl TreeChild { pub fn take_output(&mut self) -> (ChildStdout, ChildStderr); pub async fn wait(&mut self) -> std::io::Result<Option<i32>>;
    pub async fn kill_tree(&mut self); }    // also on drop
// transfer/tool/mod.rs
pub struct ToolCommand { pub program: PathBuf, pub args: Vec<String>, pub dir: PathBuf }
pub async fn run_tool(cmd: &ToolCommand, target: &Path, sink: Arc<dyn ProgressSink>, cancel: CancellationToken, stall: Duration)
    -> Result<PathBuf, TransferError>;   // the final path of the produced file
```

`run_tool`: refuses a `program` that is not absolute (`TransferError::Unsupported("the tool path is not a full path")`) before starting anything; creates `cmd.dir`; starts the program there with `cmd.args` as they are; `set_connections(1)`; every stdout line goes through `parse_progress` and `Tally` into `sink.set_loaded` / `sink.set_total`; the last `TOOL_STDERR_LINES` stderr lines are kept. On `cancel`: `kill_tree`, `Err(Cancelled)`, the work folder stays (the next run continues its partial file). No output line for `stall`: `kill_tree`, `Err(Network("the tool stopped responding"))`. Exit code not 0: `classify_failure`. Exit 0: list `cmd.dir` (blocking, off the runtime), `pick_output`, `final_path` (a `None` is `Err(Unsupported("the tool produced an unusable file name"))`; no output file is `Err(Host("the tool finished without a file"))`), rename the file there, remove the work folder, report the file's length as loaded and total, `set_connections(0)` on every way out.

- [ ] **Step 1:** Write the fake tool and its own test in `tests/tool.rs`: `fake_tool_answers_version_and_refuses_unknown_options` (`--version` prints `2026.01.01-fake`; `--exec x -- http://h.test/watch/a` exits 2; a query for `/watch/a` parses as JSON with title `Clip a`). Run `cargo test -p ferrofetch-core --features test-util --test tool`; expect PASS for this test. Then run `cargo test --workspace --exclude ferrofetch-ui --no-run`; expect success (if the bin is not built without `--features test-util`, add the flag to the test command in `README.md` under "Running the tests" in this task).
- [ ] **Step 2:** Write failing tests. Pure ones in the modules:

```rust
#[test] fn parses_recorded_progress_lines() {
    assert_eq!(parse_progress("ferrofetch|1048576|10485760|NA"), Some(ToolProgress { downloaded: 1048576, total: Some(10485760) }));
    assert_eq!(parse_progress("ferrofetch|524288|NA|2097152.0"), Some(ToolProgress { downloaded: 524288, total: Some(2097152) }));
    assert_eq!(parse_progress("ferrofetch|1024.0|NA|NA"), Some(ToolProgress { downloaded: 1024, total: None }));
    assert_eq!(parse_progress("ferrofetch|  2048|4096|NA\r"), Some(ToolProgress { downloaded: 2048, total: Some(4096) }));
    for junk in ["", "[download] Destination: media.mp4", "ferrofetch|NA|NA|NA", "ferrofetch|1|2", "ferrofetch|-5|1|1", "ferrofetch|1e400|1|1", "x ferrofetch|1|2|3"] {
        assert_eq!(parse_progress(junk), None, "{junk}"); } }
#[test] fn tally_adds_up_the_files_of_one_run() { let mut t = Tally::default(); let p = |d, total| ToolProgress { downloaded: d, total };
    assert_eq!(t.feed(p(100, Some(1000))), (100, Some(1000))); assert_eq!(t.feed(p(1000, Some(1000))), (1000, Some(1000)));
    assert_eq!(t.feed(p(50, Some(400))), (1050, Some(1400)));     // the count fell: a second file began
    assert_eq!(t.feed(p(400, None)), (1400, None)); }
#[test] fn failures_are_worded_from_the_tools_last_error() { let tail = |s: &[&str]| s.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(classify_failure(Some(1), &tail(&["WARNING: x", "ERROR: [fake] gone: Video unavailable"])), TransferError::Host("[fake] gone: Video unavailable".into()));
    assert_eq!(classify_failure(Some(1), &tail(&["ERROR: unable to download video data: HTTP Error 503: Service Unavailable"])), TransferError::Http(503));
    assert_eq!(classify_failure(Some(1), &tail(&["ERROR: unable to download video data: HTTP Error 403: Forbidden"])), TransferError::Http(403));
    for net in ["ERROR: Connection reset by peer", "ERROR: The read operation timed out", "ERROR: Temporary failure in name resolution", "ERROR: [Errno 11001] getaddrinfo failed"] {
        assert!(matches!(classify_failure(Some(1), &tail(&[net])), TransferError::Network(_)), "{net}"); }
    assert_eq!(classify_failure(Some(3), &[]), TransferError::Host("the tool ended with exit code 3".into()));
    assert_eq!(classify_failure(None, &[]), TransferError::Host("the tool was ended".into()));
    let long = format!("ERROR: {}", "x".repeat(900)); assert!(classify_failure(Some(1), &tail(&[&long])).to_string().chars().count() <= MAX_TOOL_MESSAGE_CHARS); }
#[test] fn picks_the_finished_file_and_names_it_after_the_link() {
    let f = |n: &str, s| (n.to_string(), s);
    assert_eq!(pick_output(&[f("media.mp4.part", 9), f("media.f1.mp4.ytdl", 1), f("media.webm", 5), f("other.txt", 99)]), Some("media.webm".into()));
    assert_eq!(pick_output(&[f("media.mp4.part", 9)]), None);
    assert_eq!(final_name("Clip a.mp4", "media.webm"), "Clip a.webm"); assert_eq!(final_name("Clip a.mp4", "media.mp4"), "Clip a.mp4");
    assert_eq!(final_name("Clip a.en.vtt", "media.en.vtt"), "Clip a.en.vtt"); assert_eq!(final_name("Clip", "media.mkv"), "Clip.mkv");
    assert_eq!(final_path(Path::new("C:\\dl\\p\\..\\..\\evil.mp4"), "media.mp4"), None);
    assert_eq!(tool_work_dir(Path::new("C:\\dl\\p\\Clip a.mp4"), LinkId(7)), Path::new("C:\\dl\\p\\.ferrofetch-tool-7")); }
```

and, in `tests/tool.rs`, against the fake tool (helper `cmd(dir, url) -> ToolCommand` with args `["--ignore-config","--newline","--progress-template",PROGRESS_TEMPLATE,"-P",<dir>,"-o","media.%(ext)s","-f","b","--",<url>]`; a recording sink; `STALL = 5 s` unless said):

```rust
async fn tool_writes_the_file_and_reports_progress()   // size=400000: Ok(path) == <folder>/Clip a.mp4 with 400000 bytes; the sink saw rising `set_loaded` values ending at 400000 and total Some(400000); work folder gone
async fn cancel_ends_the_whole_process_tree_and_keeps_the_partial_file()   // child=1&hang=1, cancel after the first progress: Err(Cancelled) within 2 s; heartbeat.txt has the same length 300 ms later and 600 ms later; media.mp4.part exists
async fn a_second_run_continues_the_partial_file()     // first run exit_at=half: Err(Network(_)); second run Ok; the log's second line has resumed_from >= half
async fn the_tools_error_is_the_failure()              // fail=403: Err(Http(403)); /gone-style stderr -> Host with the tool's words
async fn a_silent_tool_is_ended()                      // hang=1, stall 300 ms: Err(Network(_)) within 2 s; a `child=1` heartbeat stops too
async fn a_relative_program_is_refused_before_anything_starts()   // program "ferrofetch-faketool": Err(Unsupported(_)); the work folder was not created
async fn a_taken_name_gets_the_next_free_one()         // target folder already has "Clip a.mp4": Ok(path) ends in "Clip a (2).mp4"
```

- [ ] **Step 3:** Run `cargo test -p ferrofetch-core --features test-util --test tool` and `cargo test -p ferrofetch-core --lib tool`; expect FAIL.
- [ ] **Step 4:** Implement. `process.rs` uses `process-wrap` (job object with kill-on-close on Windows, process group on Unix, kill on drop); if it does not build, do the same by hand with `windows-sys` and note the swap in `THIRD-PARTY.md`.
- [ ] **Step 5:** Run both commands again; expect PASS. Run `cargo test -p ferrofetch-core`; expect PASS (nothing else changed behaviour).
- [ ] **Step 6:** Commit `feat(core): fake tool for tests and running a program as a transfer`.

### Task 3: `Resolved::Tool` in the engine

**Files:** `crates/core/src/plugins/{host_plugin.rs, direct_http.rs, mod.rs}`, `src/queue/{transfer.rs, actor.rs, control.rs, config.rs, relocate.rs}`, `src/throttle/mod.rs`, `src/constants.rs`; extend `tests/tool.rs`. Add `download: None` at each of the seven existing `PluginContext { .. }` constructions (`grep -rn "PluginContext {" crates/core`).

**Interfaces — Consumes:** Task 2 (`run_tool`, `ToolCommand`, `tool_work_dir`). **Produces:**

```rust
// plugins/host_plugin.rs
pub struct ToolSlot { pub dir: PathBuf, pub rate_limit_bps: Option<u64> }           // what the engine gives a tool download: its work folder and its share of the speed limit
pub struct PluginContext { pub client: reqwest::Client, pub basic_auth: Option<(String, String)>, pub download: Option<ToolSlot> }   // `download` is Some only in `resolve`
pub struct ToolJob { pub program: PathBuf, pub args: Vec<String>, pub dir: PathBuf } // Serialize, Deserialize, Clone, Debug, PartialEq, Eq
pub enum Resolved { Ready(DownloadTarget), Wait { seconds: u32 }, Ask { text: String }, Tool(ToolJob) }
// throttle/mod.rs
impl Limiter { pub fn pause_watch(&self) -> tokio::sync::watch::Receiver<bool>; }   // true while paused; `set_paused` updates it
// constants.rs
pub const TOOL_MIN_RATE_BPS: u64 = 1024;
// queue/actor.rs
pub(super) fn tool_rate(limit_bps: Option<u64>, max_downloads: u32) -> Option<u64>;  // limit / max_downloads, at least TOOL_MIN_RATE_BPS; None without a limit
// Actor gains `tool_rate: watch::Sender<Option<u64>>`, set in `apply_speed_limit` (limit on and > 0, as for the Limiter); `Job` gains `tool_rate: watch::Receiver<Option<u64>>`
```

Behaviour, all inside the run's own task (`queue/transfer.rs`), so the actor's lifecycle code is the one every download uses:

- `build_request` becomes `plan(job, target, client) -> Result<Plan, Outcome>` with `enum Plan { Http(DownloadRequest), Tool(ToolJob) }`. It gives the plugin `download: Some(ToolSlot { dir: tool_work_dir(&target, job.link), rate_limit_bps: <current tool rate> })`. A `ToolJob` whose `dir` is not that folder, or whose `program` is not absolute, fails the link (`TransferError::Unsupported`), nothing is started.
- A tool run loops: wait until not paused (or cancelled); resolve; `run_tool(.., Duration::from_secs(TOOL_STALL_SECS))` under a child token; if pause begins or the tool rate changes while it runs, cancel the child token, wait for `run_tool` to return, and go round again (the tool continues its partial file). The link stays `Downloading` and keeps its slot meanwhile, as a paused HTTP download does.
- `Ok(path)`: when the file name differs from the target's, send `Internal::Renamed { link, run, name }` (exists already), then `Outcome::Finished`. Errors go through the existing `failure(job, e)`, so retries, waits and `max_retries` apply unchanged. The checksum and `max_chunks` are not used.
- `DirectHttp::handles` becomes false for a URL with `media_part(url).is_some()`, so a part link is never fetched as a file. When `registry.find` finds nothing for a link with `has_media_part(&job.url)`, the reason is `"Video sites are switched off, or this host is no longer on the list (Settings, Video sites)"`.
- `control.rs`: `reset` and `remove` (both remove modes) add `tool_work_dir(&target, id)` to `delete`; `actor.rs::delete_files` removes a folder with `remove_dir_all` when the path is one whose name starts with `TOOL_WORK_PREFIX`, and a missing one is fine.
- `relocate.rs`: when a link's files move to another folder, its work folder in the old one is removed in the same blocking job after the move succeeded (the tool starts over in the new folder).
- `config.rs` needs no new code beyond `apply_speed_limit`: a changed limit or `max_downloads` reaches running tool jobs through the watch.

- [ ] **Step 1:** Failing tests in `tests/tool.rs`, with the harness of `tests/queue.rs` copied (`harness_full(retry_ms, Registry::with(vec![Arc::new(FakeToolPlugin), Arc::new(DirectHttp)]))`). `FakeToolPlugin` handles host `tool.test`, checks as `Online` with name `Clip.mp4`, and resolves to `Resolved::Tool(ToolJob { program: fake_tool(), args: [.. "-P", slot.dir, "-o", "media.%(ext)s", "--limit-rate" + rate when Some, "-f", "b", "--", url], dir: slot.dir })`; links are added with `add_direct` as `http://tool.test/watch/a?size=..&step_ms=..&log=..`.

```rust
#[test] fn tool_rate_is_an_equal_share() { assert_eq!(tool_rate(None, 3), None); assert_eq!(tool_rate(Some(300_000), 3), Some(100_000));
    assert_eq!(tool_rate(Some(2000), 20), Some(TOOL_MIN_RATE_BPS)); assert_eq!(tool_rate(Some(5000), 0), Some(5000)); }
async fn a_tool_link_downloads_with_normal_progress()     // Progress ticks with rising bytes_loaded and connections 1; ends Finished, size == file length, Notice::PackageFinished, file in the package folder
async fn tool_links_count_against_the_slots()             // max_downloads 2, max_per_host 2, four slow links: never more than 2 Downloading (tracked from events); all Finished
async fn stop_ends_the_process_and_start_resumes()        // child=1: after `stop()` the heartbeat stops and the link is Queued; `start()`: Finished, the log's last line has resumed_from > 0
async fn pause_ends_the_process_and_resume_continues()    // set_paused(true): heartbeat stops, link still Downloading; set_paused(false): Finished with resumed_from > 0
async fn stop_items_and_force_start_work_on_a_tool_link() // Stopped, then Finished
async fn a_failing_tool_retries_then_fails_with_its_reason()   // exit_at -> one retry wait (state Waiting), then Finished; fail=403 -> Failed { reason contains "403" } with no retry
async fn removing_a_link_deletes_its_work_folder()        // RemoveMode::ListOnly while downloading: `.ferrofetch-tool-<id>` gone when `remove` returns, no heartbeat growth
async fn reset_deletes_the_work_folder_and_starts_over()  // after reset and start: the log's last line has resumed_from null
async fn the_speed_limit_is_passed_and_shared()           // limit 300000 on, max_downloads 3: the logged args hold "--limit-rate","100000"; changing the limit to 600000 while it runs logs a new start with "200000"
async fn a_job_outside_its_work_folder_is_refused()       // plugin variant answering dir = downloads root: Failed, the log file was never written
async fn the_produced_extension_renames_the_link()        // plugin variant with "-f","ba": link name becomes "Clip.m4a", file exists under it
async fn moving_a_package_removes_the_old_work_folder()   // stop mid-way, `update_package` save_to elsewhere: old `.ferrofetch-tool-<id>` gone; start: Finished in the new folder
async fn a_part_link_without_a_plugin_fails_with_the_switch_off_reason()   // registry [DirectHttp] alone, link "http://127.0.0.1:9/w#ferrofetch-part=video" forced: Failed { reason contains "Video sites are switched off" }
```

- [ ] **Step 2:** Run `cargo test -p ferrofetch-core --features test-util --test tool`; expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p ferrofetch-core --features test-util`; expect PASS, the existing suites included.
- [ ] **Step 5:** Commit `feat(core): tool jobs as transfers (Resolved::Tool)`.

### Task 4: The plugin `tool_media`

**Files:** `crates/core/src/plugins/tool_media/{mod.rs, args.rs, meta.rs, query.rs}` (new), `plugins/{host_plugin.rs, registry.rs, direct_http.rs, mod.rs}`, `queue/{actor.rs, config.rs}`, `constants.rs`; `tests/media.rs` (new).

**Interfaces — Consumes:** Tasks 1 to 3. **Produces:**

```rust
// plugins/host_plugin.rs: two provided methods
fn settings_changed(&self, _settings: &Settings) {}      // cheap, never blocks; called with the engine's settings at start and after every change
async fn crawl_named(&self, cx: &PluginContext, url: &Url) -> Result<Crawled, PluginError> { /* crawl(), no name */ }
pub struct Crawled { pub package_name: Option<String>, pub links: Vec<Url> }
// plugins/registry.rs
impl Registry { pub fn settings_changed(&self, s: &Settings); }      // every plugin; `with_builtin()` is now [ToolMedia::new(), DirectHttp]
// constants.rs
pub const TOOL_QUERY_SECS: u64 = 60;   pub const TOOL_JSON_MAX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PLAYLIST_ENTRIES: usize = 5000;   pub const MEDIA_CACHE_ENTRIES: usize = 2000;
// plugins/tool_media/mod.rs
pub struct ToolMedia;   // id "tool-media"; holds the video settings behind a std RwLock and the cache of what crawls and checks learned
impl ToolMedia { pub fn new() -> ToolMedia; pub fn with_query_timeout(t: Duration) -> ToolMedia; }
pub const FEATURE_OFF: &str = "Video sites are switched off in the settings.";
// plugins/tool_media/args.rs (pure)
pub fn query_args(url: &Url) -> Vec<String>;    // ["--ignore-config","--dump-single-json","--flat-playlist","--no-warnings","--",url]
pub fn format_selection(q: VideoQuality, ffmpeg: bool) -> &'static str;
pub fn download_args(v: &VideoSettings, part: &MediaPart, url: &Url, slot: &ToolSlot) -> Vec<String>;
// plugins/tool_media/meta.rs (pure)
pub struct MediaInfo { pub title: String, pub url: Url, pub size: Option<u64>, pub subtitle_langs: Option<Vec<String>> }
pub struct Listing { pub playlist_title: Option<String>, pub videos: Vec<MediaInfo> }
pub fn parse_listing(json: &serde_json::Value, page: &Url) -> Result<Listing, PluginError>;
pub fn part_links(info: &MediaInfo, parts: &VideoParts, languages: &[String]) -> Vec<Url>;   // order: video, audio, subtitles per language, thumbnail, description
pub fn part_file_name(title: &str, part: &MediaPart) -> String;   // sanitize_file_name(title) + ".mp4" | ".m4a" | ".<lang>.vtt" | ".jpg" | ".description"
// plugins/tool_media/query.rs
pub async fn tool_json(program: &Path, url: &Url, timeout: Duration) -> Result<serde_json::Value, PluginError>;
```

Rules:

- `handles(url)`: true only when `enabled`, `tool_path` is not empty, the scheme is `http` or `https`, and `host_listed(host, &hosts)`. One read lock, no allocation beyond the host text. `rules`: `max_chunks Some(1)`, `resumable Some(true)`.
- `settings_changed` copies `settings.video`. The actor calls `registry.settings_changed(&settings)` in `Actor::new` and in `update_settings` right after the new settings are in place.
- `tool_json`: `spawn_tree(program, &query_args(url), <the program's folder>)`; the tree is ended at the timeout (`PluginError::Network("yt-dlp did not answer in time")`) or when stdout passes `TOOL_JSON_MAX_BYTES` (`Failed`); exit code not 0 is `Failed(<classify_failure's text>)`; unreadable JSON is `Failed("yt-dlp answered with something that is not JSON")`.
- `parse_listing`: `_type == "playlist"`: `playlist_title` from `title`, one `MediaInfo` per entry with an `http(s)` `url` or `webpage_url` (others skipped, at most `MAX_PLAYLIST_ENTRIES`), title from `title`, else `id`. Anything else is one video: `webpage_url` (else `page`), `filesize` or `filesize_approx`, the keys of `subtitles`. A video with `is_live == true` or `live_status == "is_live"` is skipped in a playlist and is `Failed("Live streams are not supported.")` alone. An empty title becomes `FALLBACK_FILE_NAME`'s stem.
- `crawl_named(page)`: needs the feature on (else `Failed(FEATURE_OFF)`, nothing started); `tool_json`; `parse_listing`; each video goes into the cache under its URL without fragment; links are `part_links` with `video.parts` and `video.subtitle_languages` (when a video's own languages are known, only those of them); `package_name` is `sanitize_file_name` of the playlist title, or of the one video's title. `crawl` returns the links.
- `check(url)`: for a part link, the cached `MediaInfo` (a miss runs `tool_json` on the video URL once and fills the cache); name `part_file_name`, size only for `MediaPart::Video`, `Online`, `resumable Some(true)`. Tool exit code not 0: `Offline`. Timeout or a start that failed: `Unknown`. A URL without a part marker: name from the URL, `Availability::WebPage` (so "Scan page for links" is offered).
- `resolve(url)`: a part link with `cx.download` gives `Resolved::Tool(ToolJob { program: tool_path, args: download_args(..), dir: slot.dir })`; feature off: `Failed(FEATURE_OFF)`; no marker: `Failed("Scan this page for its videos first.")`.
- `format_selection`: with ffmpeg `Best "bv*+ba/b"`, `UpTo1080 "bv*[height<=1080]+ba/b[height<=1080]"`, `UpTo720 "bv*[height<=720]+ba/b[height<=720]"`; without `"b"`, `"b[height<=1080]"`, `"b[height<=720]"`.

- [ ] **Step 1:** Failing tests. Pure, in the modules (`slot = ToolSlot { dir: "C:\\dl\\p\\.ferrofetch-tool-7".into(), rate_limit_bps: None }`, `u = https://video.example/watch?v=1`):

```rust
#[test] fn download_args_for_a_video() { let v = VideoSettings::default();
    assert_eq!(download_args(&v, &MediaPart::Video, &u, &slot), ["--ignore-config", "--no-playlist", "--newline", "--no-warnings", "--progress-template", PROGRESS_TEMPLATE,
        "-P", "C:\\dl\\p\\.ferrofetch-tool-7", "-o", "media.%(ext)s", "-f", "b", "--", "https://video.example/watch?v=1"]); }
#[test] fn ffmpeg_and_the_limit_add_their_options() { /* ffmpeg_path set, UpTo720, rate Some(100000): the same list with "--limit-rate","100000","--ffmpeg-location",<path> before "-f","bv*[height<=720]+ba/b[height<=720]" */ }
#[test] fn each_part_has_its_options() { /* between "media.%(ext)s" and "--":  Audio ["-f","ba/b"] (plus "-x" with ffmpeg);  Subtitles("de") ["--skip-download","--write-subs","--write-auto-subs","--sub-langs","de"];
    Thumbnail ["--skip-download","--write-thumbnail"];  Description ["--skip-download","--write-description"] */ }
#[test] fn the_url_is_always_last_after_two_dashes() { for raw in ["https://video.example/-rf", "https://video.example/watch?v=--exec", "https://video.example/a b"] {
    for args in [query_args(&url(raw)), download_args(&VideoSettings::default(), &MediaPart::Video, &url(raw), &slot)] {
        let n = args.len(); assert_eq!(args[n - 2], "--"); assert!(args[n - 1].starts_with("https://")); assert_eq!(args.iter().filter(|a| *a == "--").count(), 1); assert_eq!(args[0], "--ignore-config"); } } }
#[test] fn format_selection_by_quality() { /* the six strings above */ }
#[test] fn reads_a_single_video_and_a_playlist() { /* the fake tool's two documents as literals: one video (title "Clip a", size Some(1048576), langs ["de","en"] in any order); playlist "List 3" with 3 videos, sizes None, langs None */ }
#[test] fn skips_what_is_not_a_web_link_or_is_live() { /* entry url "file:///c:/x" and one is_live entry are left out; a lone live video is Err(Failed("Live streams are not supported.")) */ }
#[test] fn part_links_follow_the_chosen_parts() { /* all parts on, languages ["en","fr"], video langs ["en","de"]: fragments video, audio, subtitles:en, thumbnail, description in that order; langs None: subtitles:en and subtitles:fr */ }
#[test] fn file_names_are_safe() { assert_eq!(part_file_name("Clip a", &MediaPart::Subtitles("en".into())), "Clip a.en.vtt");
    let n = part_file_name("..\\..\\evil", &MediaPart::Video); assert!(!n.contains(['\\', '/']) && n.ends_with(".mp4") && !n.starts_with('.'));
    assert!(part_file_name(&"a".repeat(400), &MediaPart::Video).len() <= MAX_FILE_NAME_LEN + 4); }
#[test] fn handles_only_when_on_configured_and_listed() { /* ToolMedia::new() + settings_changed: off -> false; on without tool_path -> false; on + path: "https://www.video.example/w" true (hosts ["video.example"]),
    "https://other.example/w" false, "ftp://video.example/w" false; after settings_changed with the host removed -> false */ }
```

and in `tests/media.rs`, the plugin alone against the fake tool (`cx` with `download` as needed; settings with `enabled`, `tool_path = fake_tool()`, `hosts = ["127.0.0.1"]`):

```rust
async fn crawl_of_a_video_gives_its_parts_and_name()    // /watch/a, parts video+audio+thumbnail: 3 links with those fragments, package_name Some("Clip a")
async fn crawl_of_a_playlist_names_the_package_after_it()   // /list/3, video only: 3 links to /watch/v1..v3#ferrofetch-part=video, package_name Some("List 3")
async fn check_names_parts_without_a_second_tool_run()  // after the crawl (log= in the URL): checks of all three parts give "Clip a.mp4" (size Some(1048576)), "Clip a.m4a", "Clip a.jpg", Online; the log has exactly one line
async fn check_after_a_restart_asks_the_tool_once()     // fresh ToolMedia, two part checks of one video: Online, one log line
async fn an_unavailable_video_is_offline()              // /gone#ferrofetch-part=video: Availability::Offline
async fn a_hanging_tool_is_given_up_on()                // with_query_timeout(300 ms): crawl of /hang is Err(Network(_)) within 2 s; check of /hang#ferrofetch-part=video is Unknown
async fn garbage_and_live_are_refused()                 // /garbage: Err(Failed(_)); /live: Err(Failed("Live streams are not supported."))
async fn resolve_builds_the_job_for_the_slot()          // Resolved::Tool with program == fake_tool(), dir == slot.dir, args == download_args(..)
async fn nothing_runs_while_the_feature_is_off()        // enabled false: handles false; crawl_named and resolve are Err(Failed(FEATURE_OFF)); the log file does not exist
```

- [ ] **Step 2:** Run `cargo test -p ferrofetch-core --features test-util --test media` and `cargo test -p ferrofetch-core --lib tool_media`; expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p ferrofetch-core --features test-util`; expect PASS.
- [ ] **Step 5:** Commit `feat(core): tool_media plugin`.

### Task 5: Video pages in the Link Grabber

**Files:** `crates/core/src/plugins/host_plugin.rs`, `plugins/tool_media/mod.rs`, `queue/{grabber.rs, checks.rs, scan.rs, mod.rs, actor.rs}`; extend `tests/media.rs`.

**Interfaces — Consumes:** Task 4 (`crawl_named`, `Crawled`). **Produces:**

```rust
// plugins/host_plugin.rs: provided
fn expands(&self, _url: &Url) -> bool { false }   // true: this link is a page to crawl as soon as it is added, not a file to check. Cheap.
// ToolMedia::expands(url) == handles(url) && media_part(url).is_none()
// queue/mod.rs
Internal::Expanded { link: LinkId, gen: u64, found: Result<Crawled, String> }
// queue/checks.rs
impl Actor { pub(super) fn spawn_expand(&self, link: LinkId, gen: u64, url: Url); }   // like `spawn_scan`, calling `crawl_named`, panics caught the same way
// queue/scan.rs
impl Actor { pub(super) fn on_expanded(&mut self, id: LinkId, gen: u64, found: Result<Crawled, String>); }
```

Behaviour: wherever the grabber starts a check for a link (`take_in`, `resume_pastes`, `check_again`), a link whose plugin `expands` it gets `spawn_expand` in place of the check, with the same `grabber.begin` bookkeeping; it shows as `Checking`. `on_expanded` (stale reports dropped by `take_report`, the paste's count closed with `finish_one`, as in `on_scanned`): with links found and the page link still in the Grabber, the links are taken in with `take_in(urls, Intake::new(overrides, Some(page_url), None))`, where `overrides` are the page link's paste's (so the user's folder, package name, priority and auto start hold) with `package_name` filled from `Crawled.package_name` only when the user gave none; then the page link is dropped (`drop_grabber_link`, `settle_leavers`). With none found or an error: the page link stays, `Queued`, `Availability::WebPage`, and a `Notice::Warning` says why (`"No videos were found on <url>."` / `"<url> could not be read: <error>"`). Ends with `after_grabber_change`. The existing "Scan page for links" on such a link goes through `scan_page` and `crawl` unchanged.

- [ ] **Step 1:** Failing tests in `tests/media.rs` (engine with `Registry::with_builtin()`, the harness of `tests/grabber.rs` copied; helper `video_on(h)` sets `enabled`, `tool_path = fake_tool()`, `hosts = ["127.0.0.1"]`; URLs are `http://127.0.0.1:9/...`, which nothing listens on and nothing needs to):

```rust
async fn a_video_page_becomes_a_package_of_its_parts()    // parts video+audio+thumbnail; add /watch/a: one Grabber package "Clip a" with links named ["Clip a.mp4","Clip a.m4a","Clip a.jpg"], all Online, urls ending in the three fragments; no link without a fragment is left
async fn a_playlist_becomes_one_package_named_after_it()  // /list/3: package "List 3", 3 links "Clip v1.mp4".."Clip v3.mp4"
async fn the_users_package_name_and_folder_win()          // AddLinksRequest.package_name "Mine", save_to <dir>: package "Mine" in <dir>
async fn adding_the_same_video_again_adds_nothing()       // second add_links of /watch/a: link count unchanged
async fn parts_download_into_the_package_folder()         // confirm, start: all Finished; <downloads>/Clip a.mp4, .m4a, .jpg exist; no `.ferrofetch-tool-*` folder left
async fn an_evil_title_stays_in_the_package_folder()      // /evil: after download every new file is directly inside the package's save_to; nothing was created above it
async fn a_page_that_cannot_be_read_stays_with_a_warning() // /gone: Notice::Warning containing "could not be read"; the link is Queued, WebPage
async fn with_the_feature_off_the_tool_is_never_started() // enabled false, add /watch/a?log=<file>: the link is checked by direct HTTP (not Online), no package "Clip a", the log file does not exist
async fn switching_off_fails_queued_parts_with_a_reason() // parts in Downloads, then enabled false, start: Failed { reason contains "Video sites are switched off" }; the log shows no download start
async fn a_cut_off_expansion_resumes_after_a_restart()    // `abort_for_tests` right after `add_links` returns (the page link is saved as Checking), open the engine again on the same folder: the package "Clip a" appears
async fn auto_add_and_auto_start_reach_the_parts()        // grabber.auto_add on, auto_start true: parts end Finished without confirm
```

- [ ] **Step 2:** Run `cargo test -p ferrofetch-core --features test-util --test media`; expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p ferrofetch-core --features test-util`; expect PASS (the grabber suite included).
- [ ] **Step 5:** Commit `feat(core): video pages expand into parts in the link grabber`.

### Task 6: Getting the tool: find, version, download and verify

**Files:** `crates/core/src/tools/{mod.rs, locate.rs, version.rs, install.rs}` (new), `src/lib.rs`, `tests/tools.rs` (new); `crates/shared/src/requests.rs`; `crates/app/src/commands/{mod.rs, system.rs, video.rs (new)}`.

**Interfaces — Produces:**

```rust
// shared/requests.rs
pub enum ToolProgram { YtDlp, Ffmpeg }                                  // serde like the other request enums
pub struct ToolInstall { pub path: String, pub updated: bool }          // what `video_tool_get` answers; `updated == false`: the file there already matched the release
// COMMAND_NAMES gains (sorted): "pick_file", "video_tool_detect", "video_tool_get", "video_tool_version"
// core::tools
pub const TOOL_RELEASE_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/";
pub const TOOL_SUMS_FILE: &str = "SHA2-256SUMS";
pub const TOOL_MAX_BYTES: u64 = 200 * 1024 * 1024;   pub const SUMS_MAX_BYTES: u64 = 64 * 1024;
pub const TOOLS_FOLDER: &str = "tools";              pub const DOWNLOAD_SUFFIX: &str = ".download";
pub const TOOL_VERSION_SECS: u64 = 15;               pub const MAX_VERSION_CHARS: usize = 64;
pub fn release_file_name() -> &'static str;          // windows "yt-dlp.exe"; macos "yt-dlp_macos"; linux aarch64 "yt-dlp_linux_aarch64"; other linux "yt-dlp_linux"
pub fn program_names(p: ToolProgram) -> &'static [&'static str];   // windows ["yt-dlp.exe"] / ["ffmpeg.exe"]; elsewhere ["yt-dlp"] / ["ffmpeg"]
pub fn find_on_path(names: &[&str], path_var: &std::ffi::OsStr) -> Option<PathBuf>;   // first existing file; entries that are empty, relative or "." are skipped; the current folder is never looked in
pub async fn tool_version(program: &Path) -> Result<String, String>;   // "<program> --version", first line, trimmed, cut to MAX_VERSION_CHARS; refuses a path that is not absolute; tree ended after TOOL_VERSION_SECS
#[async_trait] pub trait ReleaseFetch: Send + Sync { async fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>; }
pub struct HttpFetch; impl HttpFetch { pub fn new(user_agent: &str) -> Result<HttpFetch, String>; }   // https and http only, stops reading past max_bytes
pub fn sum_for(sums: &str, file_name: &str) -> Option<String>;          // the 64 hex digits (lower case) of the line "<hex>  <file_name>" or "<hex> *<file_name>"; the name must match whole
pub async fn install_tool(fetch: &dyn ReleaseFetch, base_url: &str, file_name: &str, tools_dir: &Path) -> Result<ToolInstall, String>;
```

`install_tool`: fetch `base_url + TOOL_SUMS_FILE` (at most `SUMS_MAX_BYTES`), `sum_for(file_name)` (missing: `"The release lists no checksum for <file>."`). If `tools_dir/file_name` exists and its SHA-256 is that sum: `updated: false`, nothing more is fetched. Otherwise fetch `base_url + file_name` (at most `TOOL_MAX_BYTES`), hash the bytes in memory, and on a mismatch return `"The downloaded file does not match its published checksum; it was not kept."` with nothing written. On a match write `tools_dir/<file_name>.download`, set it executable on Unix, rename it over `tools_dir/file_name`; a failed rename removes the `.download` file. Hashing and file work run in `spawn_blocking`. The file is never started here.

Shell commands (`commands/video.rs`, `pick_file` beside `pick_folder` in `system.rs`), all added to `command_table!` and to `SHELL_COMMANDS` in the command test:

```rust
pub async fn pick_file(app: AppHandle, window: WebviewWindow) -> Result<Option<String>, String>;   // the system file picker
pub fn video_tool_detect(program: ToolProgram) -> Option<String>;                                   // find_on_path(program_names(program), PATH)
pub async fn video_tool_version(state: State<'_, AppState>) -> Result<Option<String>, String>;     // None while `video.enabled` is false or no path is set; else tool_version(settings.video.tool_path)
pub async fn video_tool_get(state: State<'_, AppState>) -> Result<ToolInstall, String>;            // install_tool(HttpFetch, base, release_file_name(), data_dir/tools)
```

`video_tool_version` takes no path from the page: it reads the engine's settings (`state.engine().await?.snapshot().await.settings`), so the page cannot make the shell start a file of its choosing. `video_tool_get` uses `TOOL_RELEASE_BASE`; a debug build (`cfg(debug_assertions)`) uses the environment variable `FERROFETCH_TOOL_RELEASE_BASE` instead when it is set, for the end-to-end run. It does not change the settings: the page stores the returned path in `video.tool_path` after it. The page asks the user before calling it (Task 7).

- [ ] **Step 1:** Failing tests in `tests/tools.rs` (a `TestServer` serving `yt-dlp.exe` = `pattern_bytes(300_000, 7)` and a `SHA2-256SUMS` text built in the test; `base = "<server>/"`) and the pure ones in the modules:

```rust
#[test] fn sum_for_reads_the_named_line() { let sums = format!("{a}  yt-dlp\n{b}  yt-dlp.exe\n{c} *yt-dlp_macos\n");   // a, b, c: 64 hex digits each, b in upper case
    assert_eq!(sum_for(&sums, "yt-dlp.exe"), Some(b.to_lowercase())); assert_eq!(sum_for(&sums, "yt-dlp_macos"), Some(c)); assert_eq!(sum_for(&sums, "dlp.exe"), None);
    assert_eq!(sum_for("zz  yt-dlp.exe\n", "yt-dlp.exe"), None); }
#[test] fn find_on_path_never_looks_in_the_current_folder() { /* temp dirs A (has tool.exe) and B; PATH = ["", ".", "rel\\dir", B, A] joined with the platform separator: Some(A\tool.exe);
    with the test's current folder containing tool.exe and PATH = ["", "."]: None */ }
async fn install_verifies_then_renames()                 // Ok(ToolInstall { updated: true, path: <tools>/yt-dlp.exe }); bytes equal; no ".download" file left
async fn a_wrong_checksum_keeps_nothing()                // sums line for other bytes: Err containing "does not match"; the tools folder holds no file at all
async fn a_release_without_the_files_line_is_refused()   // Err containing "no checksum"; server.hits("yt-dlp.exe") == 0
async fn an_unchanged_tool_is_not_fetched_again()        // second install: updated false, server.hits("yt-dlp.exe") == 1
async fn a_changed_release_replaces_the_tool()           // server.replace_file + new sums: updated true, bytes are the new ones
async fn an_oversized_answer_is_cut_off()                // HttpFetch::fetch(url, 1000) on the 300 kB file: Err; fewer than 100 kB were read (server.bytes_served)
async fn version_is_the_first_line()                     // tool_version(fake_tool()) == Ok("2026.01.01-fake"); tool_version(Path::new("ferrofetch-faketool")) is Err and nothing ran
```

In `crates/app/src/commands/mod.rs` extend `SHELL_COMMANDS` with the four names (the existing `command_list_matches_engine` then fails until they are registered).

- [ ] **Step 2:** Run `cargo test -p ferrofetch-core --features test-util --test tools`, `cargo test -p ferrofetch-shared` and `cargo test -p ferrofetch-app`; expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the three commands again; expect PASS. Run `git diff --stat crates/app/tauri.conf.json crates/app/capabilities`; expect no output.
- [ ] **Step 5:** Commit `feat: find, check and fetch the video tool`.

### Task 7: Settings page "Video sites" and the mock

**Files:** `crates/shared/src/view/{mod.rs, video_page.rs (new)}`; `crates/ui/src/views/settings/{mod.rs, video.rs (new)}`, `state/prefs.rs`, `i18n/{mod.rs, en.rs, de.rs}`, `backend/commands.rs`, `backend/mock/{model.rs, grabber.rs, fixtures.rs, mod.rs}`, `styles/settings.css` only if a new rule is needed.

**Interfaces — Consumes:** Task 1 (settings, checks), Task 6 (commands, `ToolProgram`, `ToolInstall`). **Produces:**

```rust
// shared::view::video_page (pure, tested on the host)
pub fn host_from_input(raw: &str) -> Result<String, SettingProblem>;      // a pasted address gives its host ("https://www.Video.Example/watch?v=1" -> "www.video.example"); otherwise the trimmed, lower-cased text; then check_video_host
pub fn language_from_input(raw: &str) -> Result<String, SettingProblem>;  // trimmed; check_subtitle_language
pub fn can_fetch_merged(v: &VideoSettings) -> bool;                       // ffmpeg_path is set: decides the hint under "Quality"
// ui::backend::commands
pub async fn pick_file() -> Result<Option<String>, String>;
pub async fn video_tool_detect(program: ToolProgram) -> Result<Option<String>, String>;
pub async fn video_tool_version() -> Result<Option<String>, String>;
pub async fn video_tool_get() -> Result<ToolInstall, String>;
// ui::state::prefs: `SettingsPage::Video` after `Extraction` (`ALL` has 11); page title `Key::PageVideo`
```

The page (`VideoPage`, built from the existing `Page`, `Toggle`, `Choice`, `TypedInput`, `ConfirmDialog` and the list pattern of `extraction.rs`'s `PasswordList`, edits through `settings.change` and `ferrofetch_shared::view::list_edit`):

1. The notice, as the page's `note` (`Key::VideoNotice`). English: "yt-dlp is a separate program with its own licence; you are responsible for what you download with it." German: "yt-dlp ist ein eigenständiges Programm mit eigener Lizenz; für das, was Sie damit herunterladen, sind Sie selbst verantwortlich."
2. Switch "Use yt-dlp for video sites" / "yt-dlp für Videoseiten verwenden" (`video.enabled`).
3. Group "yt-dlp": the path field (`video.tool_path`, refused values show the `SettingProblem` text as on the other pages); buttons "Find on this computer" (`video_tool_detect(YtDlp)`; a hit fills the field, a miss shows "Not found in the program search path"), "Choose file…" (`pick_file`), "Get yt-dlp" (opens a confirm dialog: "Ferrofetch will download the official yt-dlp release from github.com/yt-dlp/yt-dlp into its data folder and check it against the published SHA-256 sums." with Download / Cancel; then `video_tool_get`, then the path is stored) and, once a path is set, "Check for update" (the same call without the dialog's first sentence changing; `updated == false` shows "Already up to date"). While a call runs its button shows a busy state and all four are disabled. Below: "Version: <text>" from `video_tool_version`, asked again whenever the confirmed `tool_path` or `enabled` changes; "Version is shown once the switch is on" while it answers `None`. Errors go through `notices::action_failed`.
4. Group "ffmpeg (optional)": path field (`video.ffmpeg_path`), "Find on this computer" (`video_tool_detect(Ffmpeg)`), "Choose file…"; hint "Without ffmpeg, qualities that need merging are not used" while `!can_fetch_merged`.
5. Group "Video hosts": the list with remove per row, and an add bar using `host_from_input` (problem text under the field; an entry already listed says so).
6. "Quality" (`Choice` over `VideoQuality::ALL`: "Best", "Up to 1080p", "Up to 720p"), "Fetch by default" (five toggles for `video.parts`), "Subtitle languages" (list with add bar using `language_from_input`).

Every text is a `Key` with English and German; German labels must fit without clipping.

The mock: `update_settings` already covers the group. New answers in `model.rs`: `pick_file` gives `C:\Tools\yt-dlp.exe`; `video_tool_detect` gives that path for `YtDlp` and `null` for `Ffmpeg`; `video_tool_version` gives `"2026.01.01 (mock)"` when the mock's settings have the switch on and a path, else `null`; `video_tool_get` answers after 800 ms with `{ path: "C:\\Users\\Public\\Ferrofetch\\tools\\yt-dlp.exe", updated: <true the first time, false after> }`, or fails once after the debug trigger `failNextToolGet()` with the checksum sentence of Task 6. `grabber.rs`: a pasted link whose host is listed (`host_listed`) while the switch is on and a path is set becomes, after the mock's check delay, a package "Sample video" with one link per part chosen in `video.parts` (named `Sample video.mp4`, `.m4a`, `.<lang>.vtt`, `.jpg`, `.description`, URLs carrying the part fragment); with the switch off it is checked like any link. `fixtures.rs::standard()` gains one Downloads package "Sample clip" on host `video.example` with `Sample clip.mp4` (Downloading, 40 %), `Sample clip.en.vtt` (Finished) and `Sample clip.jpg` (Queued), which tick like the others.

- [ ] **Step 1:** Failing tests in `shared/src/view/video_page.rs`:

```rust
#[test] fn a_pasted_address_gives_its_host() { assert_eq!(host_from_input(" https://www.Video.Example/watch?v=1 "), Ok("www.video.example".into()));
    assert_eq!(host_from_input("Video.Example"), Ok("video.example".into())); assert_eq!(host_from_input("http://127.0.0.1:8765/x"), Ok("127.0.0.1".into()));
    for bad in ["", "   ", "a b", "ftp://", "-x.example"] { assert!(host_from_input(bad).is_err(), "{bad}"); } }
#[test] fn languages_are_trimmed_and_checked() { assert_eq!(language_from_input(" pt-BR "), Ok("pt-BR".into())); assert!(language_from_input("en,de").is_err()); }
#[test] fn merging_needs_ffmpeg() { let mut v = VideoSettings::default(); assert!(!can_fetch_merged(&v)); v.ffmpeg_path = "C:\\t\\ffmpeg.exe".into(); assert!(can_fetch_merged(&v)); }
```

  Run `cargo test -p ferrofetch-shared`; FAIL, implement, PASS.
- [ ] **Step 2:** Build the page, the wrappers and the mock's answers. Run `cargo clippy -p ferrofetch-ui --target wasm32-unknown-unknown -- -D warnings`; expect clean.
- [ ] **Step 3:** Verify in the browser pane against the mock (`trunk serve --port 1420` in `crates/ui`, `http://localhost:1420`): screenshot the page in dark and light, English and German (4), plus the confirm dialog, the "not found" state for ffmpeg, a refused host (`https://` with nothing after it), and the busy state; change every control once and confirm with the mock's `dump` that the settings hold the value; run "Find", "Choose file…", "Get yt-dlp" (confirm and cancel), "Check for update" (shows "Already up to date"), and `failNextToolGet()` (error toast, path unchanged); with the switch on, paste `https://video.example/watch?v=1` in Add Links and see the package "Sample video" with its parts, untick "Subtitles" in the quick filters and see the `.vtt` row hide; open Downloads and see "Sample clip" progressing; open "All settings", search `video.` and see the nine keys. No console errors. Stop the server.
- [ ] **Step 4:** Commit `feat(ui): settings page for video sites`.

### Task 8: End-to-end check on the real app

**Files:** `README.md`, `docs/testing/2026-12-e2e.md` (append a section "Video sites"; create the file with that section if it is not there), screenshots under `docs/testing/shots/` named `video-*.png`.

The window is driven through the WebView2 debugging port only: start the debug build with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9223` and send `Runtime.evaluate`, `Input.dispatchMouseEvent` / `Input.insertText` (events inside the page, not the system's mouse or keyboard) and `Page.captureScreenshot` over the DevTools protocol. No `SendKeys`, no cursor movement, no call that brings the window to the front. System dialogs (the file picker) are not driven: the path is entered in the field.

- [ ] **Step 1:** Build: `cargo build -p ferrofetch-core --features test-util --bin ferrofetch-faketool` and `cargo tauri build --debug --no-bundle`. Make a folder `rel` with `yt-dlp.exe` (a copy of `ferrofetch-faketool.exe`) and `SHA2-256SUMS` (one line: the lower-case `Get-FileHash -Algorithm SHA256` value, two spaces, `yt-dlp.exe`). Start `ferrofetch-testserver --port 8765 --dir rel`. Start the app with `FERROFETCH_DATA_DIR` on a temp folder, `FERROFETCH_TOOL_RELEASE_BASE=http://127.0.0.1:8765/` and the debugging port.
- [ ] **Step 2:** Drive and screenshot each; record what was seen:
  1. Settings, Video sites, as first opened (switch off, default hosts). Paste `http://127.0.0.1:8765/watch/a` now: it is listed as an ordinary link, and `Get-Process yt-dlp` finds nothing.
  2. "Get yt-dlp", confirm: the path under the data folder appears; the file's hash equals the source's. Switch on: the version reads `2026.01.01-fake`. Add host `127.0.0.1`; choose video, audio, subtitles, thumbnail, description; languages `en`, `de`.
  3. Paste `http://127.0.0.1:8765/watch/a?size=40000000&step_ms=400&steps=60`: package "Clip a" with six entries; quick filters show Video, Audio, Subtitles; untick one type.
  4. Paste `http://127.0.0.1:8765/list/5?size=2000000`: package "List 5".
  5. Confirm "Clip a", start: progress, speed and ETA on the video row; the status bar graph moves. Pause: `Get-Process yt-dlp` is empty within two seconds, the row stays "downloading" at zero speed. Resume: the bytes continue from where they were. Stop, then start: same. Speed limit on at 300 KB/s: the row settles near 100 KB/s (three slots).
  6. Remove the video row while it runs: no `yt-dlp` process, no `.ferrofetch-tool-*` folder in the package folder.
  7. Let "List 5" finish: five files in its folder, package notification, no work folders.
  8. Put a wrong line into `SHA2-256SUMS`, replace `rel\yt-dlp.exe` with other bytes, restart the test server, "Check for update": the error toast with the checksum sentence; the tool file in the data folder is unchanged (hash), no `.download` file.
  9. With a slow download running, end the app process (`Stop-Process`): no `yt-dlp` process is left. Start the app again: lists intact; start: the download completes.
  10. Switch the feature off with parts still queued, start: they fail with the "switched off" reason; no `yt-dlp` process.
  11. The page in German and in the light theme.
- [ ] **Step 3:** Run `cargo test --workspace --exclude ferrofetch-ui` (with `--features test-util` for `ferrofetch-core` if Task 2 found it is needed), `cargo clippy --workspace --exclude ferrofetch-ui -- -D warnings`, `cargo clippy -p ferrofetch-ui --target wasm32-unknown-unknown -- -D warnings`; expect clean. Run `git diff <commit before Task 1> -- crates/app/tauri.conf.json crates/app/capabilities`; expect no output.
- [ ] **Step 4:** `README.md`: a section "Video sites" after "What it does": Ferrofetch can hand pages of video sites to yt-dlp, an external program the user adds in Settings (found on the computer, chosen as a file, or downloaded from its official releases and checked against their SHA-256 sums); off by default; what can be fetched (video, audio, subtitles, thumbnail, description; single videos and playlists); what is not there (sign-in, live streams, fetching ffmpeg, automatic updates); that yt-dlp has its own licence and the user is responsible for what they download. No site is named and no link to a video is shown. Add the fake tool to "Running the tests" in one sentence.
- [ ] **Step 5:** Append the results to `docs/testing/2026-12-e2e.md` plainly: each item of Step 2 with its screenshot file and the numbers seen, what failed and was fixed (re-run the affected checks), and what was not covered (the real yt-dlp, any real site, Linux and macOS, the file picker dialog). Stop the test server and the app. Commit `docs: video sites end-to-end results and readme`.

---

## Self-review notes

- Design coverage: finding out what a page offers (Tasks 4, 5; file types Task 1); downloading (Tasks 2, 3; quality and parts Task 4); getting yt-dlp (Task 6; page Task 7); constraints (Global Constraints, Review Focus; Tasks 2, 3, 6); English and German (Tasks 1, 7); left to the builder (progress template and parsing, process tree, sharing the limit, naming and collisions, error texts: Tasks 2, 3). Non-goals untouched.
- Names used across tasks: `media_part` / `with_media_part` / `has_media_part` / `host_listed` (1 → 3, 4, 7); `PROGRESS_TEMPLATE`, `run_tool`, `ToolCommand`, `tool_work_dir`, `spawn_tree`, `classify_failure` (2 → 3, 4, 6); `ToolSlot`, `ToolJob`, `PluginContext.download` (3 → 4); `crawl_named`, `Crawled`, `ToolMedia` (4 → 5); `ToolProgram`, `ToolInstall` (6 → 7). `ToolJob` (what a plugin answers) and `ToolCommand` (what `run_tool` takes) have the same three fields on purpose: `transfer` does not depend on `plugins`; `queue/transfer.rs` copies one into the other.
- A part link's file extension is a guess until the tool has run; the engine renames the link then, through the existing `Internal::Renamed`.

## Deviations from the design, for the controller

1. **`ToolJob` carries no file name.** The design lists "the folder and the file name to produce". The tool decides the extension, so the plugin cannot name the file. The engine gives each tool download its own work folder inside the package folder (`.ferrofetch-tool-<link id>`), has the tool write `media.<ext>` there, and moves the result into the package folder under the link's name with the produced extension. This also makes "partial files" exactly one folder to delete and keeps two parts of one video from touching each other's files.
2. **More than "one answer" is added to the plugin seam.** Besides `Resolved::Tool`: `PluginContext.download` (the plugin must know the work folder and the rate to build the arguments), and three provided trait methods, `settings_changed` (a plugin's `handles` has no settings today), `expands` and `crawl_named` (today a crawl runs only when the user chooses "Scan page for links" and returns no package name; the design wants the package to appear on its own, named after the video or playlist).
3. **The speed limit is divided by the download slots (`max_downloads`), not by the tool jobs running at that moment.** A running tool's rate cannot be changed without restarting it; dividing by the running count would either let the sum pass the limit or restart every tool job whenever one starts or ends. Tool jobs are restarted only when the limit or the slot count changes. The engine's own limiter is not reduced by what tools use, as the design says, so HTTP downloads and tool jobs together can pass the limit.
4. **Pause keeps the link "downloading" with its slot** while its process is ended, as a paused HTTP download keeps its slot; resume starts the process again. The design does not say which state it shows.
5. **Link de-duplication keeps the fragment for part links.** Today the fragment is ignored when comparing links; the parts of one video differ only there.
6. **Removing a link deletes its work folder in both remove modes** (the design says removing deletes the partial files; for HTTP downloads "remove from list only" keeps the `.part`).
7. **A part link whose plugin no longer handles it (feature off, host removed) fails with a reason**; the direct-HTTP plugin refuses such links so the page is never saved under a video's name.
8. **The version is not shown while the switch is off**, because showing it means running the tool, and the design says nothing runs it then.
9. **Sizes:** only the video part shows a size before download, and entries of a playlist show none (the flat playlist answer has none; asking per video would run the tool once per entry).
10. **Platforms:** the code is written for Windows, Linux and macOS (release file names, process groups), but per the project's rule only Windows is built and tested; the path validity rule accepts Windows full paths and `/…`.
11. **The fake tool is a test-only binary of `core`** (`required-features = ["test-util"]`), not of `testserver`: Cargo hands a test only the path of binaries of its own package.

## Controller rulings on the deviations (2026-12-14)

All eleven deviations are accepted as written. Three additions bind every task:

- **The tool download uses the app's network settings.** Fetching the tool's release
  file and its sums file goes through the user's proxy and timeout settings, like any
  other request the engine makes; it must not bypass a configured proxy.
- **All three platforms must compile.** The repository is built on Windows, Linux and
  macOS by `.github/workflows/build.yml`; tests run on Windows. Nothing Windows-only
  may sit outside `cfg(windows)`, and every task's code must build on the other two.
- **Deviation 3 is stated to the user.** The settings page says in one line that the
  speed limit applies to each video download separately from ordinary downloads, so
  both together can pass it.
