//! Build script: placeholder front end for a fresh clone, then Tauri's own build step.

use std::path::Path;

/// Where Trunk puts the user interface; `tauri.conf.json` embeds this folder.
const UI_DIST_DIR: &str = "../ui/dist";

/// Shown until the real user interface has been built.
const PLACEHOLDER_PAGE: &str = "<!doctype html><html><head><meta charset=\"utf-8\">\
<title>Ferrofetch</title></head><body><p>The user interface has not been built yet. \
Run <code>trunk build</code> in <code>crates/ui</code> and rebuild the app.</p></body></html>\n";

fn main() {
    ensure_front_end_exists();
    tauri_build::build();
}

/// `crates/ui/dist` is git-ignored, so a fresh clone has no front end and the Tauri
/// macros would refuse to compile the app. Write a stand-in page, but never replace a
/// real build: an existing `index.html` is left alone.
fn ensure_front_end_exists() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let dist = Path::new(&manifest_dir).join(UI_DIST_DIR);
    let index = dist.join("index.html");
    if index.exists() {
        return;
    }
    std::fs::create_dir_all(&dist).expect("cannot create the front end folder");
    std::fs::write(&index, PLACEHOLDER_PAGE).expect("cannot write the placeholder page");
}
