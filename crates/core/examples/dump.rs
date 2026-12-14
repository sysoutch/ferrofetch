//! Prints the packages and links stored in a data folder, one line each, for checking
//! what the app saved from the command line:
//! `cargo run -p ferrofetch-core --example dump -- <data folder>`.
//! Refuses a folder that does not exist or holds no `lists.sqlite` (so a mistyped path
//! creates nothing), then loads the lists. Opening the database still switches it to WAL
//! mode, a no-op for a database the app wrote. It may run while the app is open: a WAL
//! reader does not block the app's writes.

use std::path::PathBuf;

use ferrofetch_core::storage::Store;
use ferrofetch_shared::{LinkInfo, ListKind};

fn main() {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: dump <data folder>");
        std::process::exit(2);
    };
    if !dir.join("lists.sqlite").is_file() {
        eprintln!("no lists.sqlite in {}", dir.display());
        std::process::exit(1);
    }
    let loaded = match Store::open(&dir).and_then(|store| store.load()) {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for p in &loaded.packages {
        let list = match p.list {
            ListKind::Grabber => "Grabber",
            ListKind::Downloads => "Downloads",
        };
        println!(
            "package {} [{list}] name={:?} save_to={:?} links={}",
            p.id.0,
            p.name,
            p.save_to,
            p.links.len()
        );
    }
    for l in &loaded.links {
        println!("{}", describe(l));
    }
    for s in &loaded.skipped {
        println!("skipped row {} ({:?}): {}", s.id, s.kind, s.reason);
    }
}

fn describe(l: &LinkInfo) -> String {
    let size = l.size.map_or("unknown".to_string(), |s| s.to_string());
    format!(
        "link {} package={} name={:?} size={size} state={:?} availability={:?} url={}",
        l.id.0, l.package_id.0, l.name, l.state, l.availability, l.url
    )
}
