//! Links given on the command line, by the first launch or forwarded by a second one.

use ferrofetch_core::links::find_urls;
use ferrofetch_core::Engine;
use ferrofetch_shared::{AddLinksRequest, Priority};

/// Every argument that holds at least one link, one per line, or `None` when none does.
/// The first argument is the program itself (the second launch forwards it too), and
/// no link is expected there.
pub fn link_text(args: &[String]) -> Option<String> {
    let lines: Vec<&str> = args
        .iter()
        .skip(1)
        .map(String::as_str)
        .filter(|a| !find_urls(a).is_empty())
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Adds the links among `args` to the Grabber with the default choices; nothing starts
/// by itself, the user confirms them as with any paste.
pub async fn add_links_from_args(engine: &Engine, args: &[String]) {
    let Some(text) = link_text(args) else { return };
    let request = AddLinksRequest {
        text,
        save_to: None,
        package_name: None,
        archive_password: None,
        priority: Priority::Default,
        auto_extract: None,
        auto_start: false,
    };
    if let Err(e) = engine.add_links(request).await {
        // No window is waiting for this answer; the console is all there is.
        eprintln!("Links on the command line were not added: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_arguments_with_links_are_kept_and_the_program_name_is_skipped() {
        let a = args(&[
            "C:\\x\\ferrofetch.exe",
            "--flag",
            "http://a.test/f.bin",
            "notes.txt",
            "www.b.test/g",
        ]);
        assert_eq!(
            link_text(&a).as_deref(),
            Some("http://a.test/f.bin\nwww.b.test/g")
        );
    }

    #[test]
    fn no_link_means_nothing_to_add() {
        assert_eq!(link_text(&args(&["ferrofetch.exe", "--flag"])), None);
        assert_eq!(link_text(&args(&["ferrofetch.exe"])), None);
        assert_eq!(link_text(&[]), None);
    }

    #[test]
    fn a_link_inside_a_longer_argument_is_found() {
        let a = args(&["ferrofetch.exe", "see https://a.test/f.bin, thanks"]);
        assert!(link_text(&a).is_some());
    }
}
