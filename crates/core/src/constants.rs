//! Named values shared across the engine.

/// Longest file name we create; well under the 255 limit of common file systems
/// so a `.part` suffix and a numeric de-duplication suffix still fit.
pub const MAX_FILE_NAME_LEN: usize = 200;

/// Longest tail after the last dot that still counts as an extension when truncating.
pub const MAX_EXTENSION_LEN: usize = 16;

/// Name used when nothing usable is left after cleaning.
pub const FALLBACK_FILE_NAME: &str = "download";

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

/// Characters Windows (and some servers' paths) do not allow in a file name.
pub const FORBIDDEN_NAME_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Windows device names that cannot be used as file names, with or without extension.
pub const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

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

/// Number given to the first renamed copy of an existing file (`a (2).zip`), since the
/// original counts as the first.
pub const FIRST_COPY_NUMBER: u32 = 2;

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

/// Package name used when links are added without one.
pub const DEFAULT_PACKAGE_NAME: &str = "Downloads";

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
