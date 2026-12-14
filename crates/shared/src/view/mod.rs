//! Pure presentation logic for the front end, kept here so it is tested on the host
//! (the UI crate itself only builds for wasm).

pub mod format;
pub mod frame_gate;
pub mod open_prompts;
pub mod run_controls;
pub mod settings_sync;
pub mod snapshot_loads;
pub mod startup_warnings;
