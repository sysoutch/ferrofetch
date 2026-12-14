//! The bar along the bottom: what the engine is doing, total speed with its graph,
//! how many downloads run and wait, how much is left and when it will be done.

use ferrofetch_shared::view::format;
use ferrofetch_shared::RunState;
use leptos::prelude::*;

use crate::components::speed_graph::SpeedGraph;
use crate::i18n::{self, t, Key};
use crate::state::stores;

/// Shown where a figure has no meaning right now (nothing moves).
const NO_VALUE: &str = "–";

#[component]
pub fn StatusBar() -> impl IntoView {
    let s = stores();
    let run = s.run.state;
    let totals = s.totals.totals;

    let run_key = move || match run.get() {
        RunState::Stopped => Key::RunStopped,
        RunState::Running => Key::RunRunning,
        RunState::Paused => Key::RunPaused,
        RunState::StoppingAfterCurrent => Key::RunStoppingAfterCurrent,
    };
    let run_attr = move || match run.get() {
        RunState::Stopped => "stopped",
        RunState::Running => "running",
        RunState::Paused => "paused",
        RunState::StoppingAfterCurrent => "stopping",
    };
    let speed = move || {
        let text = format::speed(totals.get().speed_bps, i18n::language());
        if text.is_empty() {
            NO_VALUE.to_string()
        } else {
            text
        }
    };
    let eta = move || {
        let totals = totals.get();
        if totals.running == 0 {
            NO_VALUE.to_string()
        } else {
            format::eta(totals.eta_secs, i18n::language())
        }
    };

    view! {
        <footer class="statusbar" aria-label=move || t(Key::StatusBarLabel)>
            <p class="run-state" data-state=run_attr>
                <span class="run-dot" aria-hidden="true"></span>
                <span>{move || t(run_key())}</span>
            </p>
            <div class="stat stat-speed">
                <SpeedGraph/>
                <span class="stat-label">{move || t(Key::StatusSpeed)}</span>
                <span class="stat-value stat-value-wide">{speed}</span>
            </div>
            <Stat label=Key::StatusRunning value=Signal::derive(move || totals.get().running.to_string())/>
            <Stat label=Key::StatusQueued value=Signal::derive(move || totals.get().queued.to_string())/>
            <Stat label=Key::StatusLeft value=Signal::derive(move || format::bytes(totals.get().bytes_left, i18n::language()))/>
            <Stat label=Key::StatusEta value=Signal::derive(eta)/>
        </footer>
    }
}

#[component]
fn Stat(label: Key, value: Signal<String>) -> impl IntoView {
    view! {
        <p class="stat">
            <span class="stat-label">{move || t(label)}</span>
            <span class="stat-value">{move || value.get()}</span>
        </p>
    }
}
