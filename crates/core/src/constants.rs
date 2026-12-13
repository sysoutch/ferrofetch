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
