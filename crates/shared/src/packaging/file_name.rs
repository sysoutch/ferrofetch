//! Turning an untrusted name into a safe local file name. Here rather than in the engine
//! because the placeholders of packagizer rules use it too.

use super::constants::{
    FALLBACK_FILE_NAME, FORBIDDEN_NAME_CHARS, MAX_EXTENSION_LEN, MAX_FILE_NAME_LEN,
    RESERVED_DEVICE_NAMES,
};

/// Makes `raw` safe as a single path component on Windows.
pub fn sanitize_file_name(raw: &str) -> String {
    // Drop leading traversal ("..\x", "./x", "/x") so a hostile name cannot climb out of the folder.
    let mut rest = raw;
    loop {
        let trimmed = rest
            .strip_prefix("..")
            .or_else(|| rest.strip_prefix('.'))
            .filter(|t| t.starts_with(['/', '\\']))
            .or_else(|| rest.strip_prefix(['/', '\\']));
        match trimmed {
            Some(t) => rest = t.trim_start_matches(['/', '\\']),
            None => break,
        }
    }

    let cleaned: String = rest
        .chars()
        .map(|c| {
            if c.is_control() || FORBIDDEN_NAME_CHARS.contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut name = cleaned
        .trim_matches(' ')
        .trim_end_matches(['.', ' '])
        .to_string();

    // "CON.tar.gz" is as reserved as "CON": Windows looks only at the part before the first dot.
    let stem = name.split('.').next().unwrap_or("").trim_end();
    if RESERVED_DEVICE_NAMES
        .iter()
        .any(|r| r.eq_ignore_ascii_case(stem))
    {
        name.insert(0, '_');
    }

    let name = truncate_keeping_extension(&name, MAX_FILE_NAME_LEN);
    let name = name.trim_end_matches(['.', ' ']);
    if name.is_empty() {
        FALLBACK_FILE_NAME.to_string()
    } else {
        name.to_string()
    }
}

/// Cuts the stem so the whole name fits in `max` bytes; the extension survives.
fn truncate_keeping_extension(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let ext_start = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= MAX_EXTENSION_LEN => i,
        _ => name.len(),
    };
    let (stem, ext) = name.split_at(ext_start);
    let mut cut = max.saturating_sub(ext.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{}", &stem[..cut], ext)
}
