//! `ferrofetch-testserver --port 8765 --dir <folder>`: serves a folder with range support,
//! for manual end-to-end runs; `.html` files are served as web pages, and files in a
//! `no-range` folder are served without range support.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use ferrofetch_testserver::{Behaviour, TestServer};

const DEFAULT_PORT: u16 = 8765;

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for item in read.flatten() {
        let p = item.path();
        if p.is_dir() {
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// File extensions served as web pages.
const PAGE_EXTENSIONS: &[&str] = &["html", "htm"];

/// Folder (at any depth) whose files are served without range support: no
/// `Accept-Ranges`, and a `Range` request gets the whole file with 200.
const NO_RANGE_FOLDER: &str = "no-range";

/// How the file at `rel` (a `/`-separated path below the served folder) is served.
fn behaviour_for(rel: &str) -> Behaviour {
    let mut parts: Vec<&str> = rel.split('/').collect();
    parts.pop(); // the file name itself does not count
    let no_range = parts.iter().any(|p| p.eq_ignore_ascii_case(NO_RANGE_FOLDER));
    Behaviour { ranges: !no_range, ..Behaviour::default() }
}

#[tokio::main]
async fn main() {
    let mut port = DEFAULT_PORT;
    let mut dir = PathBuf::from(".");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => port = args.next().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_PORT),
            "--dir" => dir = args.next().map(PathBuf::from).unwrap_or(dir),
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }
    let server = TestServer::start_on(SocketAddr::from(([127, 0, 0, 1], port))).await;
    let mut files = Vec::new();
    collect(&dir, &mut files);
    for file in files {
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let rel = file.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
        // An HTML file is served as a web page (`text/html`), so a link check sees a
        // page and a page scan can read the links on it.
        let is_page = file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| PAGE_EXTENSIONS.iter().any(|p| e.eq_ignore_ascii_case(p)));
        let url = match (is_page, String::from_utf8(bytes.clone())) {
            (true, Ok(html)) => server.add_page(&rel, &html),
            _ => server.add_file(&rel, bytes, behaviour_for(&rel)),
        };
        println!("{url}");
    }
    println!("serving {} on port {}", dir.display(), server.port());
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_in_a_no_range_folder_are_served_without_ranges() {
        assert!(!behaviour_for("no-range/whole.bin").ranges);
        assert!(!behaviour_for("sub/No-Range/whole.bin").ranges);
        assert!(behaviour_for("big-1.bin").ranges);
        assert!(behaviour_for("sub/big-1.bin").ranges);
        // Only a folder counts, not a file that happens to have the name.
        assert!(behaviour_for("no-range").ranges);
        assert!(behaviour_for("no-range.bin").ranges);
    }
}
