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

/// Characters Windows (and some servers' paths) do not allow in a file name.
pub const FORBIDDEN_NAME_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Windows device names that cannot be used as file names, with or without extension.
pub const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];
