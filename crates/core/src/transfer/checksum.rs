//! Checksums: hashing a finished file, and finding the expected value in a link,
//! response headers or a checksum file (.sfv, .md5, .sha1, .sha256).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use base64::Engine;
use ferrofetch_shared::{Checksum, ChecksumKind};
use md5::Md5;
use reqwest::header::HeaderMap;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use url::Url;

use super::download::blocking;
use super::part_file::PartFile;
use super::state_file;
use crate::constants::{CRC32_HEX_LEN, HASH_BUFFER, MD5_HEX_LEN, SHA1_HEX_LEN, SHA256_HEX_LEN};
use crate::error::TransferError;

/// One running hash of whichever kind was asked for.
enum Hasher {
    Crc32(crc32fast::Hasher),
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
}

impl Hasher {
    fn new(kind: ChecksumKind) -> Self {
        match kind {
            ChecksumKind::Crc32 => Hasher::Crc32(crc32fast::Hasher::new()),
            ChecksumKind::Md5 => Hasher::Md5(Md5::new()),
            ChecksumKind::Sha1 => Hasher::Sha1(Sha1::new()),
            ChecksumKind::Sha256 => Hasher::Sha256(Sha256::new()),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Crc32(h) => h.update(data),
            Hasher::Md5(h) => h.update(data),
            Hasher::Sha1(h) => h.update(data),
            Hasher::Sha256(h) => h.update(data),
        }
    }

    fn finish_hex(self) -> String {
        match self {
            Hasher::Crc32(h) => format!("{:08x}", h.finalize()),
            Hasher::Md5(h) => hex::encode(h.finalize()),
            Hasher::Sha1(h) => hex::encode(h.finalize()),
            Hasher::Sha256(h) => hex::encode(h.finalize()),
        }
    }
}

fn hash_file(path: &Path, kind: ChecksumKind) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Hasher::new(kind);
    let mut buf = vec![0u8; HASH_BUFFER];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hasher.finish_hex());
        }
        hasher.update(&buf[..n]);
    }
}

/// Hex digests match ignoring case; CRC-32 also ignores leading zeros because checksum
/// files in the wild sometimes drop them.
fn same_digest(kind: ChecksumKind, a: &str, b: &str) -> bool {
    if kind == ChecksumKind::Crc32 {
        return a.trim_start_matches('0').eq_ignore_ascii_case(b.trim_start_matches('0'));
    }
    a.eq_ignore_ascii_case(b)
}

/// Hashes `path` and compares with `expected`; `Err(Checksum)` on a mismatch.
/// Reads in a blocking task with a fixed buffer, as files can be many GB.
pub async fn verify(path: &Path, expected: &Checksum) -> Result<(), TransferError> {
    let owned = path.to_path_buf();
    let kind = expected.kind;
    let actual = blocking(move || hash_file(&owned, kind))
        .await?
        .map_err(|e| TransferError::Disk(format!("cannot read {}: {e}", path.display())))?;
    if same_digest(kind, &actual, &expected.hex) {
        Ok(())
    } else {
        Err(TransferError::Checksum)
    }
}

/// Checks the finished `.part` against `expected` before it becomes the target file.
/// On a mismatch the `.part` and its state are removed: resuming would only rebuild the
/// same bad bytes, and the caller must never see a corrupt file under the final name.
pub(super) async fn verify_part(
    part: PartFile,
    target: &Path,
    expected: Option<&Checksum>,
) -> Result<PartFile, TransferError> {
    let Some(expected) = expected else { return Ok(part) };
    match verify(part.path(), expected).await {
        Ok(()) => Ok(part),
        Err(TransferError::Checksum) => {
            let target = target.to_path_buf();
            let _ = blocking(move || {
                part.discard();
                let _ = state_file::remove(&target);
            })
            .await;
            Err(TransferError::Checksum)
        }
        // Could not read the file: keep it, the problem may be temporary.
        Err(other) => Err(other),
    }
}

fn hex_len(kind: ChecksumKind) -> usize {
    match kind {
        ChecksumKind::Crc32 => CRC32_HEX_LEN,
        ChecksumKind::Md5 => MD5_HEX_LEN,
        ChecksumKind::Sha1 => SHA1_HEX_LEN,
        ChecksumKind::Sha256 => SHA256_HEX_LEN,
    }
}

/// A checksum only if `hex` is a digest of the right length for `kind`; always lower-case.
fn checksum_from_hex(kind: ChecksumKind, hex: &str) -> Option<Checksum> {
    let hex = hex.trim();
    let valid = hex.len() == hex_len(kind) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| Checksum { kind, hex: hex.to_ascii_lowercase() })
}

fn kind_from_name(name: &str) -> Option<ChecksumKind> {
    match name.trim().to_ascii_lowercase().as_str() {
        "crc32" => Some(ChecksumKind::Crc32),
        "md5" => Some(ChecksumKind::Md5),
        "sha1" | "sha-1" => Some(ChecksumKind::Sha1),
        "sha256" | "sha-256" => Some(ChecksumKind::Sha256),
        _ => None,
    }
}

/// `https://host/f.zip#sha256=<hex>` (also `md5`, `sha1`, `crc32`; several may be
/// joined with `&`, the strongest wins).
pub fn checksum_from_url(url: &Url) -> Option<Checksum> {
    let found: Vec<Checksum> = url
        .fragment()?
        .split('&')
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            checksum_from_hex(kind_from_name(name)?, value)
        })
        .collect();
    strongest(found)
}

/// Strength order, so a link offering several is checked against the best one.
fn strongest(found: Vec<Checksum>) -> Option<Checksum> {
    const STRENGTH: [ChecksumKind; 4] =
        [ChecksumKind::Sha256, ChecksumKind::Sha1, ChecksumKind::Md5, ChecksumKind::Crc32];
    STRENGTH.iter().find_map(|k| found.iter().find(|c| c.kind == *k).cloned())
}

fn header_str<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name)?.to_str().ok()
}

/// Base64 digest (`Digest`, `Content-MD5`) turned into a checksum of `kind`.
fn checksum_from_base64(kind: ChecksumKind, text: &str) -> Option<Checksum> {
    let raw = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?;
    checksum_from_hex(kind, &hex::encode(raw))
}

/// Digests a server announces: `X-Checksum-Sha256/Sha1/Md5` (hex), `Digest:
/// sha-256=<base64>[, md5=<base64>]` (RFC 3230) and `Content-MD5` (base64).
pub fn checksum_from_headers(h: &HeaderMap) -> Option<Checksum> {
    let mut found = Vec::new();
    for (name, kind) in [
        ("x-checksum-sha256", ChecksumKind::Sha256),
        ("x-checksum-sha1", ChecksumKind::Sha1),
        ("x-checksum-md5", ChecksumKind::Md5),
    ] {
        found.extend(header_str(h, name).and_then(|v| checksum_from_hex(kind, v)));
    }
    if let Some(digest) = header_str(h, "digest") {
        for item in digest.split(',') {
            let Some((algo, value)) = item.split_once('=') else { continue };
            // Only sha-256, sha-1 and md5 are digests we can compute.
            let Some(kind) = kind_from_name(algo).filter(|k| *k != ChecksumKind::Crc32) else {
                continue;
            };
            found.extend(checksum_from_base64(kind, value));
        }
    }
    if let Some(value) = header_str(h, "content-md5") {
        found.extend(checksum_from_base64(ChecksumKind::Md5, value));
    }
    strongest(found)
}

/// The kind of checksum a file named like this lists, if it is a checksum file.
fn checksum_file_kind(name: &str) -> Option<ChecksumKind> {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("sfv") => Some(ChecksumKind::Crc32),
        Some("md5") => Some(ChecksumKind::Md5),
        Some("sha1") => Some(ChecksumKind::Sha1),
        Some("sha256") => Some(ChecksumKind::Sha256),
        _ => None,
    }
}

/// Whether a file of this name is a checksum file (`.sfv`, `.md5`, `.sha1`, `.sha256`).
pub fn is_checksum_file(name: &str) -> bool {
    checksum_file_kind(name).is_some()
}

/// Entries of a checksum file. The kind comes from the file name's extension; lines that
/// do not parse are skipped. Returned names are bare file names.
pub fn parse_checksum_file(name: &str, text: &str) -> Vec<(String, Checksum)> {
    let Some(kind) = checksum_file_kind(name) else { return Vec::new() };
    let text = text.trim_start_matches('\u{feff}');
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                return None;
            }
            let (file, hex) = if kind == ChecksumKind::Crc32 { split_sfv(line)? } else { split_sum(line)? };
            let file = bare_name(file);
            let checksum = checksum_from_hex(kind, hex)?;
            (!file.is_empty()).then(|| (file.to_string(), checksum))
        })
        .collect()
}

/// `name with spaces.bin 1A2B3C4D`: the CRC is the last field, the rest is the name.
fn split_sfv(line: &str) -> Option<(&str, &str)> {
    let (file, crc) = line.rsplit_once(char::is_whitespace)?;
    Some((file.trim(), crc))
}

/// GNU style `HEX  name` / `HEX *name`, or BSD style `MD5 (name) = HEX`.
fn split_sum(line: &str) -> Option<(&str, &str)> {
    if let (Some(open), Some(close)) = (line.find(" ("), line.rfind(") = ")) {
        if open < close {
            return Some((&line[open + 2..close], &line[close + 4..]));
        }
    }
    let (hex, rest) = line.split_once(char::is_whitespace)?;
    // `*` marks binary mode in GNU files; it is not part of the name.
    Some((rest.trim_start().trim_start_matches('*'), hex))
}

/// Checksum files may list `dir/file.bin` or `dir\file.bin`; the download has just the name.
fn bare_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_header_reads_base64_variants() {
        // md5("") and sha-256("") in base64.
        let mut h = HeaderMap::new();
        h.insert("digest", "SHA-256=47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=".parse().unwrap());
        let c = checksum_from_headers(&h).unwrap();
        assert_eq!(c.kind, ChecksumKind::Sha256);
        assert_eq!(c.hex, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");

        let mut h = HeaderMap::new();
        h.insert("content-md5", "1B2M2Y8AsgTpgAmY7PhCfg==".parse().unwrap());
        assert_eq!(checksum_from_headers(&h).unwrap().hex, "d41d8cd98f00b204e9800998ecf8427e");
    }

    #[test]
    fn x_checksum_headers_and_strength_order() {
        let mut h = HeaderMap::new();
        h.insert("x-checksum-md5", "D41D8CD98F00B204E9800998ECF8427E".parse().unwrap());
        assert_eq!(checksum_from_headers(&h).unwrap().hex, "d41d8cd98f00b204e9800998ecf8427e");
        h.insert("x-checksum-sha1", "da39a3ee5e6b4b0d3255bfef95601890afd80709".parse().unwrap());
        assert_eq!(checksum_from_headers(&h).unwrap().kind, ChecksumKind::Sha1);
        // Not a digest of the right length: ignored.
        let mut h = HeaderMap::new();
        h.insert("x-checksum-sha256", "abcd".parse().unwrap());
        assert!(checksum_from_headers(&h).is_none());
    }

    #[test]
    fn crc_compare_ignores_leading_zeros_and_case() {
        assert!(same_digest(ChecksumKind::Crc32, "000000AB", "ab"));
        assert!(!same_digest(ChecksumKind::Md5, "00ab", "ab"));
    }
}
