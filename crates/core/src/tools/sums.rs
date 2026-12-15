//! Reading the release's checksum list (`SHA2-256SUMS`, as `sha256sum` writes it).

/// Hex digits of a SHA-256 sum.
const SHA256_HEX_LEN: usize = 64;

/// The sum (64 lower-case hex digits) the list gives for `file_name`: the line
/// `<hex>  <file_name>` (text mode) or `<hex> *<file_name>` (binary mode). The name
/// must match whole; a line whose sum is not 64 hex digits does not count.
pub fn sum_for(sums: &str, file_name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hex, rest) = line.trim_end().split_once(' ')?;
        let name = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'))?;
        let is_sum = hex.len() == SHA256_HEX_LEN && hex.bytes().all(|b| b.is_ascii_hexdigit());
        (is_sum && name == file_name).then(|| hex.to_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_for_reads_the_named_line() {
        let (a, b, c) = ("a".repeat(64), "0123456789ABCDEF".repeat(4), "c".repeat(64));
        let sums = format!("{a}  yt-dlp\n{b}  yt-dlp.exe\n{c} *yt-dlp_macos\n");
        assert_eq!(sum_for(&sums, "yt-dlp.exe"), Some(b.to_lowercase()));
        assert_eq!(sum_for(&sums, "yt-dlp_macos"), Some(c));
        assert_eq!(sum_for(&sums, "yt-dlp"), Some(a));
        assert_eq!(sum_for(&sums, "dlp.exe"), None);
        assert_eq!(sum_for("zz  yt-dlp.exe\n", "yt-dlp.exe"), None);
    }

    #[test]
    fn windows_line_ends_are_read_too() {
        let sum = "d".repeat(64);
        assert_eq!(sum_for(&format!("{sum}  yt-dlp.exe\r\n"), "yt-dlp.exe"), Some(sum));
    }
}
