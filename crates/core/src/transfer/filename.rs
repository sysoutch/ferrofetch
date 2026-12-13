//! Turning untrusted names (URLs, headers) into safe local file names.

use percent_encoding::percent_decode_str;
use url::Url;

use crate::constants::{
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
        .map(|c| if c.is_control() || FORBIDDEN_NAME_CHARS.contains(&c) { '_' } else { c })
        .collect();
    let mut name = cleaned.trim_matches(' ').trim_end_matches(['.', ' ']).to_string();

    // "CON.tar.gz" is as reserved as "CON": Windows looks only at the part before the first dot.
    let stem = name.split('.').next().unwrap_or("").trim_end();
    if RESERVED_DEVICE_NAMES.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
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

/// Best local name for a response: `Content-Disposition` wins, then the last URL segment.
pub fn file_name_from_response(url: &Url, content_disposition: Option<&str>) -> String {
    if let Some(name) = content_disposition.and_then(disposition_file_name) {
        return sanitize_file_name(&name);
    }
    let segment = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or_default();
    let decoded = percent_decode_str(segment).decode_utf8_lossy();
    sanitize_file_name(&decoded)
}

/// Extracts the file name from a `Content-Disposition` value; `filename*` beats `filename`.
fn disposition_file_name(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for param in split_params(header).into_iter().skip(1) {
        let Some((key, value)) = param.split_once('=') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "filename*" => extended = decode_ext_value(value),
            "filename" => plain = Some(unquote(value)),
            _ => {}
        }
    }
    extended.or(plain).filter(|n| !n.is_empty())
}

/// Splits on `;` outside double quotes.
fn split_params(header: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (i, c) in header.char_indices() {
        match c {
            '\\' if quoted => {
                escaped = !escaped;
                continue;
            }
            '"' if !escaped => quoted = !quoted,
            ';' if !quoted => {
                parts.push(&header[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        escaped = false;
    }
    parts.push(&header[start..]);
    parts
}

/// Removes surrounding quotes. A backslash is kept literally (Windows paths are common here)
/// except before a quote, which is the only escape that matters for finding the end.
fn unquote(value: &str) -> String {
    match value.strip_prefix('"') {
        Some(inner) => inner.strip_suffix('"').unwrap_or(inner).replace("\\\"", "\""),
        None => value.to_string(),
    }
}

/// RFC 5987 `charset'language'percent-encoded`.
fn decode_ext_value(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let charset = parts.next()?;
    let _language = parts.next()?;
    let encoded = parts.next()?;
    let bytes: Vec<u8> = percent_decode_str(encoded).collect();
    if charset.eq_ignore_ascii_case("iso-8859-1") {
        // Latin-1 maps byte-for-char onto the first 256 code points.
        Some(bytes.iter().map(|&b| b as char).collect())
    } else {
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_file_name("a/b?.zip"), "a_b_.zip");
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("..\\x"), "x");
        assert_eq!(sanitize_file_name("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(sanitize_file_name("name. . "), "name");
        assert_eq!(sanitize_file_name("lpt1"), "_lpt1");
        assert_eq!(sanitize_file_name("console.txt"), "console.txt");
        assert_eq!(sanitize_file_name("a\u{1}b"), "a_b");
        assert_eq!(sanitize_file_name(""), "download");
        assert_eq!(sanitize_file_name("..."), "download");
    }

    #[test]
    fn truncates_but_keeps_extension() {
        let long = format!("{}.tar.gz", "a".repeat(300));
        let out = sanitize_file_name(&long);
        assert_eq!(out.len(), MAX_FILE_NAME_LEN);
        assert!(out.ends_with(".gz"));
        assert!(sanitize_file_name(&"a".repeat(300)).len() <= MAX_FILE_NAME_LEN);
        // Multi-byte characters must not be split.
        let wide = "é".repeat(300);
        assert!(sanitize_file_name(&wide).len() <= MAX_FILE_NAME_LEN);
    }

    #[test]
    fn content_disposition_cannot_escape() {
        let url = Url::parse("http://h/ignored.bin").unwrap();
        assert_eq!(
            file_name_from_response(&url, Some(r#"attachment; filename="..\..\evil.exe""#)),
            "evil.exe"
        );
        assert_eq!(
            file_name_from_response(&url, Some("attachment; filename*=UTF-8''na%C3%AFve.zip")),
            "naïve.zip"
        );
        // filename* wins over filename.
        assert_eq!(
            file_name_from_response(
                &url,
                Some("attachment; filename=\"plain.zip\"; filename*=UTF-8''fancy.zip")
            ),
            "fancy.zip"
        );
    }

    #[test]
    fn falls_back_to_url_segment() {
        let url = Url::parse("http://h/dir/my%20file.zip?x=1").unwrap();
        assert_eq!(file_name_from_response(&url, None), "my file.zip");
        let root = Url::parse("http://h/").unwrap();
        assert_eq!(file_name_from_response(&root, None), "download");
    }
}
