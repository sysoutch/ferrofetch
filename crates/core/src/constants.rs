//! Named values shared across the engine.

/// The naming values the rule code shares with the engine live in the shared crate.
pub use ferrofetch_shared::packaging::constants::{
    DEFAULT_PACKAGE_NAME, FALLBACK_FILE_NAME, FIRST_COPY_NUMBER, FORBIDDEN_NAME_CHARS,
    MAX_EXTENSION_LEN, MAX_FILE_NAME_LEN, RESERVED_DEVICE_NAMES,
};

/// Suffix of the file a transfer writes into until it is complete.
pub const PART_SUFFIX: &str = ".part";

/// Appended to the `.part` path for the chunk progress file (`name.zip.part.state`).
pub const STATE_SUFFIX: &str = ".state";

/// The state file is written here first and renamed over the old one, so a crash
/// mid-write never leaves a torn state file.
pub const STATE_TMP_SUFFIX: &str = ".tmp";

/// Longest gap between state file rewrites while bytes are arriving. Bounds how much
/// progress a crash can lose without turning every write into a file rewrite.
pub const STATE_FLUSH_MS: u64 = 1000;

/// Smallest chunk worth its own connection; below this the extra request costs more
/// than the parallelism gains.
pub const MIN_CHUNK_SIZE: u64 = 1024 * 1024;

/// Consecutive attempts without a single new byte after which a chunk worker fails the
/// download. An attempt that adds bytes resets the count; whole-download retries are a level above.
pub const CHUNK_RETRIES: u32 = 3;

/// Pause between a chunk worker's attempts, so a briefly overloaded server can recover.
pub const CHUNK_RETRY_PAUSE_MS: u64 = 500;

/// Pieces waiting for the disk writer. Bounded so a slow disk makes the network
/// readers wait instead of piling received data up in memory (about 1 MiB at the
/// typical 16 KiB piece size).
pub const WRITE_QUEUE_DEPTH: usize = 64;

/// Largest piece read from the network and charged to the speed limiter at once. Small
/// enough that pause mode reacts within a fraction of a second, large enough that the
/// per-piece bookkeeping stays negligible.
pub const READ_BLOCK: usize = 16 * 1024;

/// What a paused transfer may still move per second, whatever the configured limit.
/// Keeps connections alive (servers do not time them out) while freeing the link.
pub const PAUSE_TRICKLE_BPS: u64 = 10 * 1024;

/// First wait before a whole-download retry; each further retry doubles it.
pub const RETRY_BASE_SECS: u64 = 2;

/// Longest wait between whole-download retries, however many have failed.
pub const RETRY_MAX_SECS: u64 = 60;

/// Base wait used by `RetryPolicy::for_tests`, so retry tests finish in milliseconds.
pub const TEST_RETRY_BASE_MS: u64 = 10;

/// Bytes read from disk at a time while hashing; large enough for throughput, small
/// enough that hashing a multi-GB file never holds more than this in memory.
pub const HASH_BUFFER: usize = 256 * 1024;

/// Hex digits in each digest, used to reject malformed checksums early.
pub const CRC32_HEX_LEN: usize = 8;
pub const MD5_HEX_LEN: usize = 32;
pub const SHA1_HEX_LEN: usize = 40;
pub const SHA256_HEX_LEN: usize = 64;

/// How often running links' progress goes out as one `EngineEvent::Progress` batch. Often
/// enough for a live speed column, rare enough that the UI never drowns in events.
pub const PROGRESS_INTERVAL_MS: u64 = 250;

/// Longest gap between saves of byte counts to the list database while downloading.
/// Structural changes (states, order, edits) are saved at once; progress may lag this
/// much, which the `.part.state` beside each file makes harmless.
pub const STORE_FLUSH_MS: u64 = 2000;

/// Further tries of a list save that fails while the engine shuts down. Nothing can
/// write it afterwards, so it is worth a short wait; few, because each try may already
/// have waited out the database's own busy timeout.
pub const SHUTDOWN_SAVE_RETRIES: u32 = 2;

/// Pause before each of those tries.
pub const SHUTDOWN_SAVE_RETRY_PAUSE_MS: u64 = 250;

/// The "retrying in N s" countdown of a waiting link ticks at this pace.
pub const COUNTDOWN_INTERVAL_MS: u64 = 1000;

/// Events a slow subscriber may fall behind by before it starts losing them.
pub const EVENT_BUFFER: usize = 4096;

/// Weight (in percent) of the newest sample in the smoothed speed; the rest is the old
/// value. Smooths the jumps a 250 ms window shows without hiding real changes for long.
pub const SPEED_SMOOTHING_PERCENT: u64 = 30;

/// Bytes copied at a time when a move crosses volumes; between blocks the copy checks
/// whether the engine is closing, so a multi-GB copy never holds up a shutdown.
pub const COPY_BLOCK: usize = 1024 * 1024;

/// Reason shown on a link skipped because its file is already there.
pub const SKIPPED_EXISTS_REASON: &str = "The file already exists";

/// Shortest wait a host plugin's "wait" is honoured with, so a plugin answering "wait 0"
/// again and again cannot make the engine ask it in a tight loop.
pub const MIN_HOST_WAIT_SECS: u32 = 1;

/// Longest wait a host plugin's "wait" is honoured with (a day); longer is a mistake.
pub const MAX_HOST_WAIT_SECS: u32 = 24 * 60 * 60;

/// Ids of unreadable list rows named in the startup warning; the rest are only counted.
pub const SKIPPED_IDS_SHOWN: usize = 5;

/// Longest a finished link check waits to be reported with others that end soon after.
/// A paste of thousands of links then reaches the list in a few batches instead of one
/// event and one save per link, and a single link still shows its result at once.
pub const CHECK_REPORT_MS: u64 = 100;

/// Most of a checksum file (`.sfv`, `.md5` ...) that is read. Real ones list a few
/// hundred files in a few kB; anything beyond is not a checksum file worth holding in
/// memory.
pub const MAX_CHECKSUM_FILE_BYTES: u64 = 1024 * 1024;

/// What `add_links` says when the text holds no link at all.
pub const NO_LINKS_FOUND: &str = "No links were found in the text.";

/// Archives unpacked at the same time. Unpacking is disk-bound: two at once on one disk
/// take longer than one after the other, and one at a time keeps the order predictable.
pub const EXTRACT_PARALLEL: usize = 1;

/// Bytes copied from an archive entry to its file at a time. Bounds memory whatever the
/// entry's size, and is how often a cancel is noticed.
pub const EXTRACT_BLOCK: usize = 256 * 1024;

/// Added to an entry's name while it is written; the file is renamed to its real name
/// only once complete, so a partial file never carries the final name.
pub const EXTRACT_TEMP_SUFFIX: &str = ".ffextract";

/// Numbered alternatives tried when an entry's temporary name is taken by another file.
pub const EXTRACT_TEMP_ATTEMPTS: u32 = 100;

/// Most memory a 7z decoder (its dictionary or model) may ask for, in KiB. 7-Zip's
/// largest presets use 1.5 GiB; a crafted header asking for more is refused instead of
/// being allocated.
pub const SEVENZ_MEMORY_LIMIT_KB: usize = 2 * 1024 * 1024;

/// Names of unsafe entries listed in the warning about them; the rest are only counted.
pub const UNSAFE_NAMES_SHOWN: usize = 5;

/// Work folder of one link run by the video tool, inside its package folder
/// (`.ferrofetch-tool-<link id>`). The tool writes only there; the finished file is moved
/// out, and a stopped run leaves its partial files there for the next run to continue.
pub const TOOL_WORK_PREFIX: &str = ".ferrofetch-tool-";

/// What the tool is told to name its output inside the work folder; the file is renamed
/// after the link when it is moved out.
pub const TOOL_STEM: &str = "media";

/// Suffixes of the tool's unfinished files, which are never taken as its output.
pub const TOOL_PARTIAL_SUFFIXES: &[&str] = &[".part", ".ytdl", ".temp"];

/// No output line from the tool for this long, on either of its streams, and it is
/// taken as hung and ended. Lines on the error output count too (what yt-dlp and ffmpeg
/// say while merging), so only true silence ends it; long enough for a slow site's
/// extraction or a merge of large files that says nothing.
pub const TOOL_STALL_SECS: u64 = 120;

/// Last lines of the tool's error output kept to word a failure.
pub const TOOL_STDERR_LINES: usize = 20;

/// Longest failure reason taken from the tool's own words, as shown in the link row.
pub const MAX_TOOL_MESSAGE_CHARS: usize = 300;

/// Least speed a tool download is given when the speed limit is shared among the
/// downloads, so a tiny limit over many slots never asks the tool for (almost) nothing.
pub const TOOL_MIN_RATE_BPS: u64 = 1024;

/// Reason shown on a video part link that no plugin takes any more.
pub const VIDEO_SITES_OFF_REASON: &str =
    "Video sites are switched off, or this host is no longer on the list (Settings, Video sites)";

/// Longest a question to the video tool (what is behind a page) may take before it and
/// everything it started are ended. Long enough for a slow site's extraction of a large
/// playlist; a crawl or a check never waits longer than this.
pub const TOOL_QUERY_SECS: u64 = 60;

/// Most of the tool's JSON answer that is read. A flat playlist of thousands of entries
/// is a few MB; anything beyond is not an answer worth holding in memory.
pub const TOOL_JSON_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Most videos of one playlist taken in; the rest are left out, so one page cannot flood
/// the Link Grabber.
pub const MAX_PLAYLIST_ENTRIES: usize = 5000;

/// Most videos whose title and size the video plugin remembers between a crawl and the
/// checks of its parts. A forgotten video costs one more run of the tool, so the whole
/// of the longest playlist taken in must fit, with room for a second one crawled while
/// the first one's parts are still being checked.
pub const MEDIA_CACHE_ENTRIES: usize = 2 * MAX_PLAYLIST_ENTRIES;
// A smaller memory would start the tool once per video for the end of a long playlist.
const _: () = assert!(MEDIA_CACHE_ENTRIES >= MAX_PLAYLIST_ENTRIES);
