//! What a full folder path looks like on the system the engine runs on, and where a
//! save folder that is not one ends up. The one place that knows about path styles: the
//! settings check, the placement of new links and the engine's folder changes ask here.

use serde::{Deserialize, Serialize};

/// How the system writes paths.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathStyle {
    /// `D:\Downloads`, `d:/x`, or a share `\\server\share`.
    Windows,
    /// `/home/me/Downloads`.
    Unix,
}

impl PathStyle {
    /// The style of the system this code was built for. Meaningless in the page
    /// (WebAssembly knows no file system); the page uses `path_style` instead.
    pub const fn native() -> PathStyle {
        if cfg!(windows) {
            PathStyle::Windows
        } else {
            PathStyle::Unix
        }
    }

    /// An example of a full folder path, for messages.
    pub const fn example(self) -> &'static str {
        match self {
            PathStyle::Windows => "D:\\Downloads",
            PathStyle::Unix => "/home/me/Downloads",
        }
    }
}

/// The style that applies where the engine runs: the system's own in the engine and the
/// shell; in the page, what the shell answered (`set_page_path_style`), and `None` until
/// then, when either style is accepted and the engine has the last word.
pub fn path_style() -> Option<PathStyle> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(PathStyle::native())
    }
    #[cfg(target_arch = "wasm32")]
    {
        page::get()
    }
}

/// The page records the shell's path style once, right after it has asked for it.
/// Outside the page (the engine, the shell, and the page's own code when it is built
/// for the host to run its tests) the system's own style is in force and stays so.
pub fn set_page_path_style(style: PathStyle) {
    #[cfg(target_arch = "wasm32")]
    page::set(style);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = style;
}

#[cfg(target_arch = "wasm32")]
mod page {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::PathStyle;

    const UNKNOWN: u8 = 0;
    const WINDOWS: u8 = 1;
    const UNIX: u8 = 2;

    static STYLE: AtomicU8 = AtomicU8::new(UNKNOWN);

    pub fn set(style: PathStyle) {
        let code = match style {
            PathStyle::Windows => WINDOWS,
            PathStyle::Unix => UNIX,
        };
        STYLE.store(code, Ordering::Relaxed);
    }

    pub fn get() -> Option<PathStyle> {
        match STYLE.load(Ordering::Relaxed) {
            WINDOWS => Some(PathStyle::Windows),
            UNIX => Some(PathStyle::Unix),
            _ => None,
        }
    }
}

fn is_windows_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

/// A drive with a separator (`D:\x`, `d:/x`) or a network share (`\\server\share`).
/// `D:relative` and `\rooted` depend on the current drive or folder and do not count.
fn is_windows_absolute(text: &str) -> bool {
    let mut chars = text.chars();
    let first_three = (chars.next(), chars.next(), chars.next());
    let drive = matches!(
        first_three,
        (Some(letter), Some(':'), Some(sep)) if letter.is_ascii_alphabetic() && is_windows_separator(sep)
    );
    let share = matches!(
        first_three,
        (Some(a), Some(b), Some(name))
            if is_windows_separator(a) && is_windows_separator(b) && !is_windows_separator(name)
    );
    drive || share
}

/// Whether `text` is a full folder path in `style`; with `None`, in either style.
pub fn is_absolute_folder(text: &str, style: Option<PathStyle>) -> bool {
    match style {
        Some(PathStyle::Windows) => is_windows_absolute(text),
        Some(PathStyle::Unix) => text.starts_with('/'),
        None => is_windows_absolute(text) || text.starts_with('/'),
    }
}

/// Where a package's files go when the folder asked for is `given`: a full path is
/// taken as it is (without surrounding blanks), nothing (or only blanks) means the
/// download folder, and anything else is a folder inside the download folder. Never
/// relative: the engine would resolve that against whatever folder the program happened
/// to be started in. The separator used for joining is the one `download_dir` shows.
pub fn resolve_save_folder(given: &str, download_dir: &str) -> String {
    resolve_save_folder_as(given, download_dir, path_style())
}

/// `resolve_save_folder` for a stated path style.
pub fn resolve_save_folder_as(given: &str, download_dir: &str, style: Option<PathStyle>) -> String {
    let given = given.trim();
    if given.is_empty() {
        return download_dir.to_string();
    }
    if is_absolute_folder(given, style) || download_dir.is_empty() {
        return given.to_string();
    }
    // `\movies` or `/movies` on Windows means "on the current drive": inside the
    // download folder like any other folder that is not a full path.
    let inside = given.trim_start_matches(is_windows_separator);
    if inside.is_empty() {
        return download_dir.to_string();
    }
    let separator = if download_dir.contains('\\') { '\\' } else { '/' };
    let base = download_dir.trim_end_matches(is_windows_separator);
    // A bare root (`/`, or `D:\` cut to `D:`) keeps its separator through the join.
    format!("{base}{separator}{inside}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Option<PathStyle> = Some(PathStyle::Windows);
    const UNIX: Option<PathStyle> = Some(PathStyle::Unix);

    #[test]
    fn windows_full_paths_are_drives_and_shares() {
        for path in ["D:\\Downloads", "d:/x", "C:\\", "\\\\server\\share\\dl", "//server/share"] {
            assert!(is_absolute_folder(path, WIN), "{path}");
        }
        for path in ["Downloads", "D:relative", "\\rooted", "/home/me", "", "..\\x", "D:"] {
            assert!(!is_absolute_folder(path, WIN), "{path}");
        }
    }

    #[test]
    fn unix_full_paths_start_at_the_root() {
        for path in ["/home/me/Downloads", "/", "/mnt/disk two/dl"] {
            assert!(is_absolute_folder(path, UNIX), "{path}");
        }
        for path in ["Downloads", "~/Downloads", "D:\\Downloads", "./x", "", "\\\\server\\share"] {
            assert!(!is_absolute_folder(path, UNIX), "{path}");
        }
    }

    #[test]
    fn an_unknown_style_accepts_both() {
        assert!(is_absolute_folder("D:\\Downloads", None));
        assert!(is_absolute_folder("/home/me", None));
        assert!(!is_absolute_folder("Downloads", None));
    }

    #[test]
    fn the_native_style_is_the_one_in_force_outside_the_page() {
        assert_eq!(path_style(), Some(PathStyle::native()));
        assert!(is_absolute_folder(PathStyle::native().example(), path_style()));
    }

    #[test]
    fn a_full_path_is_taken_as_given() {
        assert_eq!(resolve_save_folder_as(" E:\\films ", "D:\\dl", WIN), "E:\\films");
        assert_eq!(resolve_save_folder_as("/mnt/films", "/home/me/dl", UNIX), "/mnt/films");
    }

    #[test]
    fn nothing_given_is_the_download_folder() {
        assert_eq!(resolve_save_folder_as("", "D:\\dl", WIN), "D:\\dl");
        assert_eq!(resolve_save_folder_as("   ", "/home/me/dl", UNIX), "/home/me/dl");
        assert_eq!(resolve_save_folder_as("\\", "D:\\dl", WIN), "D:\\dl");
    }

    #[test]
    fn anything_else_is_a_folder_inside_the_download_folder() {
        assert_eq!(resolve_save_folder_as("movies", "D:\\dl", WIN), "D:\\dl\\movies");
        assert_eq!(resolve_save_folder_as("movies\\new", "D:\\dl\\", WIN), "D:\\dl\\movies\\new");
        assert_eq!(resolve_save_folder_as("\\movies", "D:\\dl", WIN), "D:\\dl\\movies");
        assert_eq!(resolve_save_folder_as("movies", "d:/dl", WIN), "d:/dl/movies");
        assert_eq!(resolve_save_folder_as("movies", "\\\\nas\\share", WIN), "\\\\nas\\share\\movies");
        assert_eq!(resolve_save_folder_as("movies", "/home/me/dl", UNIX), "/home/me/dl/movies");
        assert_eq!(resolve_save_folder_as("movies/new", "/home/me/dl/", UNIX), "/home/me/dl/movies/new");
        // The other system's full path is not one here.
        assert_eq!(resolve_save_folder_as("D:\\films", "/home/me/dl", UNIX), "/home/me/dl/D:\\films");
    }

    #[test]
    fn a_download_folder_that_is_a_bare_root_stays_one() {
        assert_eq!(resolve_save_folder_as("movies", "/", UNIX), "/movies");
        assert_eq!(resolve_save_folder_as("movies", "D:\\", WIN), "D:\\movies");
    }

    #[test]
    fn without_a_download_folder_there_is_nothing_to_resolve_against() {
        assert_eq!(resolve_save_folder_as("movies", "", WIN), "movies");
    }

    #[test]
    fn the_style_travels_as_a_plain_word() {
        assert_eq!(serde_json::to_string(&PathStyle::Unix).unwrap(), "\"unix\"");
        assert_eq!(serde_json::from_str::<PathStyle>("\"windows\"").unwrap(), PathStyle::Windows);
    }
}
