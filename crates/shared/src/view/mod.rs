//! Pure presentation logic for the front end, kept here so it is tested on the host
//! (the UI crate itself only builds for wasm).

pub mod amounts;
pub mod confirm_outcome;
pub mod filters;
pub mod format;
pub mod frame_gate;
pub mod grabber_counts;
pub mod list_edit;
pub mod open_prompts;
pub mod prompt_memory;
pub mod proxy_secret;
pub mod recent_folders;
pub mod removal;
pub mod rows;
pub mod rule_check;
pub mod rule_draft;
pub mod run_controls;
pub mod selection;
pub mod settings_sync;
pub mod snapshot_loads;
pub mod sort;
pub mod startup_warnings;
pub mod typed_password;
pub mod video_page;
pub mod window;
