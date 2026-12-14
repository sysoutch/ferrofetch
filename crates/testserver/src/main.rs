//! `ferrofetch-testserver --port 8765 --dir <folder>`: serves a folder with range support,
//! for manual end-to-end runs; `.html` files are served as web pages.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use ferrofetch_testserver::{Behaviour, TestServer};

const DEFAULT_PORT: u16 = 8765;

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for item in read.flatten() {
        let p = item.path();
        if p.is_dir() {
            collect(root, &p, out);
        } else {
            out.push(p);
        }
    }
}

/// File extensions served as web pages.
const PAGE_EXTENSIONS: &[&str] = &["html", "htm"];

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
    collect(&dir, &dir, &mut files);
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
            _ => server.add_file(&rel, bytes, Behaviour::default()),
        };
        println!("{url}");
    }
    println!("serving {} on port {}", dir.display(), server.port());
    std::future::pending::<()>().await;
}
