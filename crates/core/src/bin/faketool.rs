//! `ferrofetch-faketool`: a stand-in for the video tool (yt-dlp) that the engine's tests
//! run instead of the real one. It never opens a network connection: what it prints and
//! writes depends only on its arguments and on the path and query of the URL it is
//! given after `--`. Built only with the `test-util` feature, so no release contains it.
//!
//! URL paths: `/watch/<id>`, `/list/<n>`, `/evil`, `/dash`, `/live` describe videos and
//! playlists (a list's entries keep the list's query, so `log=` follows them);
//! `/gone` fails, `/garbage` prints no JSON, `/hang` never ends. `/split` is a video
//! offered only as separate picture and sound, as many sites do: downloading it with a
//! selection of single files that hold both (`b…`) fails with the real tool's message,
//! one that merges (`bv*…+ba…`) works.
//! Query parameters (download): `size`, `steps`, `step_ms`, `fail=403`, `exit_at=<bytes>`,
//! `hang=1`, `merge_ms=<ms>` (after the file, only error-output lines for that long, as
//! a long merge), `child=1` (with `beat_dir=<dir>` for where its heartbeat goes, the `-P`
//! folder otherwise), and `log=<path>` (also for queries), which records every call
//! (its arguments and the folder it was started in).
//! Query parameters (query): `busy=<dir>` with `query_ms=<ms>` marks the query as running
//! in `<dir>` for `query_ms` before it answers; a query that finds another one running
//! there writes `<dir>/overlap`, so tests see whether queries ever ran at once.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

/// What `--version` prints.
const VERSION: &str = "2026.01.01-fake";
/// Exit code for a call the real tool would refuse as wrong usage.
const EXIT_USAGE: i32 = 2;
/// Exit code for a failed query or download.
const EXIT_FAILED: i32 = 1;
/// The page whose video is offered only as separate picture and sound.
const SPLIT_PATH: &str = "/split";
/// The real tool's error when nothing offered matches the selection, as `/split` gives it.
const FORMAT_UNAVAILABLE: &str = "ERROR: [fake] split: Requested format is not available. \
     Use --list-formats for a list of available formats";
/// How a selection of the audio stream alone starts (`ba/b`).
const AUDIO_SELECTION: &str = "ba";

/// Defaults of the download query parameters.
const DEFAULT_SIZE: u64 = 262_144;
const DEFAULT_STEPS: u64 = 8;
const DEFAULT_STEP_MS: u64 = 50;

/// What a query reports as the approximate size of every video.
const APPROX_SIZE: u64 = 1_048_576;
/// Bytes of every side file (`--skip-download` with subtitles, thumbnail, description).
const SIDE_FILE_BYTES: usize = 64;
/// Subtitle language written when `--sub-langs` names none.
const DEFAULT_SUB_LANG: &str = "en";

/// How often a long merge (`merge_ms`) prints a line to the error output.
const MERGE_LINE_MS: u64 = 50;

/// How often the `--fake-child` process appends to its heartbeat file.
const HEARTBEAT_MS: u64 = 50;
const HEARTBEAT_FILE: &str = "heartbeat.txt";
/// How long "for ever" sleeps at a time.
const FOREVER_NAP: Duration = Duration::from_secs(3600);

/// While a query runs with `busy=<dir>`: this file exists in `<dir>`.
const BUSY_FILE: &str = "busy";
/// Written into `<dir>` by a query that found another one running there.
const OVERLAP_FILE: &str = "overlap";

/// The progress template's prefix the tool removes before printing it.
const TEMPLATE_PREFIX: &str = "download:";
/// Template fields and what replaces them.
const FIELD_DOWNLOADED: &str = "%(progress.downloaded_bytes)s";
const FIELD_TOTAL: &str = "%(progress.total_bytes)s";
const FIELD_ESTIMATE: &str = "%(progress.total_bytes_estimate)s";
const NOT_AVAILABLE: &str = "NA";
/// The output template's extension placeholder: the stem is what comes before it.
const EXT_PLACEHOLDER: &str = ".%(ext)s";
/// Partial file suffix, as yt-dlp names it.
const PART_SUFFIX: &str = ".part";

/// Options that take no value.
const FLAGS: &[&str] = &[
    "--ignore-config",
    "--no-playlist",
    "--newline",
    "--no-warnings",
    "-x",
    "--skip-download",
    "--write-subs",
    "--write-auto-subs",
    "--write-thumbnail",
    "--write-description",
    "--dump-single-json",
    "--flat-playlist",
    "--version",
];
/// Options followed by a value.
const VALUED: &[&str] = &[
    "--progress-template",
    "-P",
    "-o",
    "--limit-rate",
    "--ffmpeg-location",
    "-f",
    "--sub-langs",
    // Taken and logged with the other arguments, never used: the fake tool opens no
    // connection, so tests see the proxy only in the log.
    "--proxy",
];

/// The internal option that turns this program into the heartbeat child.
const FAKE_CHILD: &str = "--fake-child";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(FAKE_CHILD) {
        heartbeat(Path::new(args.get(1).map(String::as_str).unwrap_or(".")));
    }
    if args == ["--version"] {
        println!("{VERSION}");
        return;
    }
    let call = match Call::parse(&args) {
        Ok(call) => call,
        Err(message) => fail(EXIT_USAGE, &message),
    };
    let url = Url::parse(&call.url);
    let download = (!call.has("--dump-single-json")).then(|| Download::from(&call));
    // Recorded before anything else, so even a call that fails later is in the log.
    if let Some(log) = url.query.get("log") {
        let resumed = download
            .as_ref()
            .and_then(|d| d.as_ref().ok())
            .and_then(Download::resumed_from);
        // The folder it was started in, so tests see that it never runs from theirs.
        let cwd = std::env::current_dir().ok();
        let line = json!({ "args": args, "resumed_from": resumed, "cwd": cwd });
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .expect("open the log");
        writeln!(file, "{line}").expect("write the log");
    }
    match url.path.as_str() {
        "/gone" => fail(EXIT_FAILED, "ERROR: [fake] gone: Video unavailable"),
        "/hang" => sleep_for_ever(),
        _ => {}
    }
    match download {
        None => {
            let busy = Busy::enter(&url);
            query(&url);
            drop(busy);
        }
        Some(Err(message)) => fail(EXIT_USAGE, &message),
        Some(Ok(d)) => d.run(&call, &url),
    }
}

/// Prints `message` to stderr and ends with `code`.
fn fail(code: i32, message: &str) -> ! {
    eprintln!("{message}");
    process::exit(code);
}

fn sleep_for_ever() -> ! {
    loop {
        thread::sleep(FOREVER_NAP);
    }
}

/// The `--fake-child` process: appends a line to `<dir>/heartbeat.txt` until it is ended.
fn heartbeat(dir: &Path) -> ! {
    let path = dir.join(HEARTBEAT_FILE);
    loop {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "beat");
        }
        thread::sleep(Duration::from_millis(HEARTBEAT_MS));
    }
}

/// The command line: options before `--`, the URL after it.
struct Call {
    flags: Vec<String>,
    values: HashMap<String, String>,
    url: String,
}

impl Call {
    fn parse(args: &[String]) -> Result<Call, String> {
        let mut flags = Vec::new();
        let mut values = HashMap::new();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            if arg == "--" {
                let url = it.next().ok_or("fake tool: no URL after --")?.clone();
                return Ok(Call { flags, values, url });
            }
            if VALUED.contains(&arg.as_str()) {
                let value = it
                    .next()
                    .ok_or_else(|| format!("fake tool: {arg} needs a value"))?;
                values.insert(arg.clone(), value.clone());
            } else if FLAGS.contains(&arg.as_str()) {
                flags.push(arg.clone());
            } else if arg.starts_with('-') {
                return Err(format!("fake tool: unknown option {arg}"));
            }
        }
        Err("fake tool: no -- before the URL".into())
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }

    fn value(&self, option: &str) -> Option<&str> {
        self.values.get(option).map(String::as_str)
    }
}

/// The parts of the URL the fake tool looks at. Hand-parsed: the tool depends on `std`
/// and `serde_json` only.
struct Url {
    /// `scheme://host[:port]`
    origin: String,
    path: String,
    query: HashMap<String, String>,
    /// The URL without its query and fragment.
    page: String,
    /// The URL without its fragment: what a video reports as its own page, so a query
    /// such as `log=` stays on the links made from it.
    link: String,
    /// `?` and the query, or nothing when there is none: what a list's entries keep.
    query_suffix: String,
}

impl Url {
    fn parse(url: &str) -> Url {
        let page = url.split(['?', '#']).next().unwrap_or(url).to_string();
        let link = url.split('#').next().unwrap_or(url).to_string();
        let query_text = url
            .split('#')
            .next()
            .and_then(|u| u.split_once('?'))
            .map(|(_, q)| q)
            .unwrap_or("");
        let query = query_text
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (percent_decode(k), percent_decode(v))
            })
            .collect();
        let after_scheme = page.find("://").map_or(0, |i| i + 3);
        let path_start = page[after_scheme..]
            .find('/')
            .map_or(page.len(), |i| after_scheme + i);
        Url {
            origin: page[..path_start].to_string(),
            path: page[path_start..].to_string(),
            query,
            page,
            link,
            query_suffix: if query_text.is_empty() {
                String::new()
            } else {
                format!("?{query_text}")
            },
        }
    }

    fn number(&self, key: &str, default: u64) -> u64 {
        self.query
            .get(key)
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A query marked as running (`busy=<dir>`), held `query_ms` long; leaving unmarks it.
struct Busy(Option<PathBuf>);

impl Busy {
    fn enter(url: &Url) -> Busy {
        let Some(dir) = url.query.get("busy").map(PathBuf::from) else {
            return Busy(None);
        };
        let marker = dir.join(BUSY_FILE);
        // `create_new` fails when the file is there: another query is running.
        if OpenOptions::new().write(true).create_new(true).open(&marker).is_err() {
            fs::write(dir.join(OVERLAP_FILE), "overlap").expect("write the overlap file");
            return Busy(None);
        }
        thread::sleep(Duration::from_millis(url.number("query_ms", 0)));
        Busy(Some(marker))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        if let Some(marker) = &self.0 {
            let _ = fs::remove_file(marker);
        }
    }
}

/// `--dump-single-json`: one JSON document by the URL's path.
fn query(url: &Url) {
    let path = url.path.as_str();
    let doc = if let Some(id) = path.strip_prefix("/watch/") {
        video(id, &format!("Clip {id}"), url)
    } else if let Some(n) = path.strip_prefix("/list/") {
        let n: u64 = n.parse().unwrap_or(0);
        let entries: Vec<Value> = (1..=n)
            .map(|i| {
                let id = format!("v{i}");
                json!({ "_type": "url", "id": id, "title": format!("Clip {id}"), "url": format!("{}/watch/{id}{}", url.origin, url.query_suffix) })
            })
            .collect();
        json!({ "_type": "playlist", "title": format!("List {n}"), "entries": entries })
    } else {
        match path {
            "/evil" => video("evil", "..\\..\\evil", url),
            "/dash" => video("dash", "-rf", url),
            SPLIT_PATH => video("split", "Clip split", url),
            "/live" => {
                let mut doc = video("live", "Clip live", url);
                doc["is_live"] = json!(true);
                doc
            }
            "/garbage" => {
                println!("not json");
                return;
            }
            _ => fail(
                EXIT_FAILED,
                &format!("ERROR: [fake] Unsupported URL: {}", url.page),
            ),
        }
    };
    println!("{doc}");
}

fn video(id: &str, title: &str, url: &Url) -> Value {
    json!({
        "_type": "video",
        "id": id,
        "title": title,
        "webpage_url": url.link,
        "ext": "mp4",
        "filesize_approx": APPROX_SIZE,
        "subtitles": { "en": [{}], "de": [{}] },
    })
}

/// What a download call writes and where.
struct Download {
    dir: PathBuf,
    stem: String,
    template: String,
    ext: &'static str,
}

impl Download {
    fn from(call: &Call) -> Result<Download, String> {
        let (Some(dir), Some(output), Some(template)) = (
            call.value("-P"),
            call.value("-o"),
            call.value("--progress-template"),
        ) else {
            return Err("fake tool: -P, -o and --progress-template are required".into());
        };
        let stem = output
            .split(EXT_PLACEHOLDER)
            .next()
            .unwrap_or(output)
            .to_string();
        let format = call.value("-f").unwrap_or("");
        let ext = if format.starts_with(AUDIO_SELECTION) {
            "m4a"
        } else {
            "mp4"
        };
        Ok(Download {
            dir: PathBuf::from(dir),
            stem,
            template: template
                .strip_prefix(TEMPLATE_PREFIX)
                .unwrap_or(template)
                .to_string(),
            ext,
        })
    }

    /// The finished file's path.
    fn target(&self) -> PathBuf {
        self.dir.join(format!("{}.{}", self.stem, self.ext))
    }

    /// How much of the main `.part` is already on disk, if there is one.
    fn resumed_from(&self) -> Option<u64> {
        fs::metadata(part_of(&self.target())).ok().map(|m| m.len())
    }

    fn run(&self, call: &Call, url: &Url) {
        if call.has("--skip-download") {
            self.side_files(call);
            return;
        }
        let format = call.value("-f").unwrap_or("");
        let merge = format.contains('+');
        // Separate picture and sound only: a whole video needs them merged; the sound
        // alone is one of the streams.
        if url.path == SPLIT_PATH && !merge && !format.starts_with(AUDIO_SELECTION) {
            fail(EXIT_FAILED, FORMAT_UNAVAILABLE);
        }
        if merge && call.value("--ffmpeg-location").is_none() {
            fail(
                EXIT_FAILED,
                "ERROR: You have requested merging of multiple formats but ffmpeg is not installed",
            );
        }
        if url.query.get("child").map(String::as_str) == Some("1") {
            // A run that succeeds removes its work folder; a heartbeat kept elsewhere
            // still shows whether the child outlived it.
            let beat_dir = url.query.get("beat_dir").map(PathBuf::from);
            start_child(beat_dir.as_deref().unwrap_or(&self.dir));
        }
        if merge {
            let parts = [
                self.dir.join(format!("{}.f1.mp4", self.stem)),
                self.dir.join(format!("{}.f2.m4a", self.stem)),
            ];
            let mut merged = Vec::new();
            for part in &parts {
                self.write_file(part, url);
                merged.extend(fs::read(part).expect("read a format"));
            }
            fs::write(self.target(), merged).expect("write the merged file");
            for part in &parts {
                fs::remove_file(part).expect("remove a format");
            }
        } else {
            self.write_file(&self.target(), url);
        }
        Download::long_merge(url.number("merge_ms", 0));
    }

    /// A merge that keeps the standard output silent for `ms`, writing only to the
    /// error output meanwhile.
    fn long_merge(ms: u64) {
        let mut left = ms;
        while left > 0 {
            eprintln!("[Merger] Merging formats into \"media.mp4\"");
            let nap = left.min(MERGE_LINE_MS);
            thread::sleep(Duration::from_millis(nap));
            left -= nap;
        }
    }

    /// Writes `<path>.part` in steps from where it stands, printing progress after each,
    /// then renames it to `path`. May fail or hang on the way as the query asks.
    fn write_file(&self, path: &Path, url: &Url) {
        let size = url.number("size", DEFAULT_SIZE);
        let steps = url.number("steps", DEFAULT_STEPS).max(1);
        let step_ms = url.number("step_ms", DEFAULT_STEP_MS);
        let part = part_of(path);
        let start = fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(size);
        // A `.part` already at or past the point was written by the run that failed there.
        let exit_at = url
            .query
            .get("exit_at")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|at| start < *at);
        let fail_403 = url.query.get("fail").map(String::as_str) == Some("403");
        let hang = url.query.get("hang").map(String::as_str) == Some("1");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)
            .expect("open the .part");
        let mut written = start;
        for step in 1..=steps {
            let goal = start + (size - start) * step / steps;
            file.write_all(&vec![b'x'; (goal - written) as usize])
                .expect("write the .part");
            file.flush().expect("flush the .part");
            written = goal;
            self.print_progress(written, size);
            if exit_at.is_some_and(|at| written >= at) {
                fail(EXIT_FAILED, "ERROR: Connection reset by peer");
            }
            if fail_403 && step == steps / 2 {
                fail(
                    EXIT_FAILED,
                    "ERROR: unable to download video data: HTTP Error 403: Forbidden",
                );
            }
            if hang {
                sleep_for_ever();
            }
            if step < steps {
                thread::sleep(Duration::from_millis(step_ms));
            }
        }
        drop(file);
        fs::rename(&part, path).expect("rename the .part");
    }

    fn print_progress(&self, written: u64, size: u64) {
        let line = self
            .template
            .replace(FIELD_DOWNLOADED, &written.to_string())
            .replace(FIELD_TOTAL, &size.to_string())
            .replace(FIELD_ESTIMATE, NOT_AVAILABLE);
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    /// `--skip-download`: only the side files asked for.
    fn side_files(&self, call: &Call) {
        let mut names = Vec::new();
        if call.has("--write-description") {
            names.push(format!("{}.description", self.stem));
        }
        if call.has("--write-thumbnail") {
            names.push(format!("{}.jpg", self.stem));
        }
        if call.has("--write-subs") {
            let langs = call.value("--sub-langs").unwrap_or(DEFAULT_SUB_LANG);
            names.extend(
                langs
                    .split(',')
                    .filter(|l| !l.is_empty())
                    .map(|l| format!("{}.{l}.vtt", self.stem)),
            );
        }
        for name in names {
            fs::write(self.dir.join(name), [b'x'; SIDE_FILE_BYTES]).expect("write a side file");
        }
    }
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

/// Starts this program again as the heartbeat child, which outlives this process unless
/// whoever started the tool ends the whole tree.
// Never waited for on purpose: the child is meant to outlive this process.
#[allow(clippy::zombie_processes)]
fn start_child(dir: &Path) {
    let me = std::env::current_exe().expect("own path");
    Command::new(me)
        .arg(FAKE_CHILD)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the child");
}
