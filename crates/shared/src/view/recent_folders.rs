//! The add-links dialog's recently used folders: newest first, each once (Windows
//! paths compare without letter case), at most `MAX_RECENT_FOLDERS`.

/// How many folders the list keeps.
pub const MAX_RECENT_FOLDERS: usize = 8;

/// `recent` with `folder` used now: moved (or put) first.
pub fn remember(recent: &[String], folder: &str) -> Vec<String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return recent.to_vec();
    }
    std::iter::once(folder.to_string())
        .chain(
            recent
                .iter()
                .filter(|f| !f.eq_ignore_ascii_case(folder))
                .cloned(),
        )
        .take(MAX_RECENT_FOLDERS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn newest_first_once_and_capped() {
        let r = remember(&[], "D:\\Movies");
        assert_eq!(r, list(&["D:\\Movies"]));
        let r = remember(&r, "E:\\ISOs");
        assert_eq!(r, list(&["E:\\ISOs", "D:\\Movies"]));
        // Used again (in another letter case, with blanks around): moves first, once,
        // spelled as just used.
        let r = remember(&r, "  d:\\movies ");
        assert_eq!(r, list(&["d:\\movies", "E:\\ISOs"]));
        // A blank folder is not a folder.
        assert_eq!(remember(&r, "   "), r);
        // The oldest go beyond the limit.
        let mut r = Vec::new();
        for i in 0..MAX_RECENT_FOLDERS + 3 {
            r = remember(&r, &format!("C:\\f{i}"));
        }
        assert_eq!(r.len(), MAX_RECENT_FOLDERS);
        assert_eq!(r[0], format!("C:\\f{}", MAX_RECENT_FOLDERS + 2));
        assert_eq!(r[MAX_RECENT_FOLDERS - 1], "C:\\f3");
    }
}
