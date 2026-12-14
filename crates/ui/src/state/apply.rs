//! Engine events into the stores: one function per event kind, every kind handled.

use ferrofetch_shared::{
    EngineEvent, LinkId, LinkInfo, ListKind, Notice, PackageId, PackageInfo, ProgressTick,
    RunState, Settings, Snapshot, UserPrompt,
};
use leptos::prelude::*;

use super::stores;

pub fn apply(event: EngineEvent) {
    match event {
        EngineEvent::PackagesUpserted(packages) => packages_upserted(packages),
        EngineEvent::LinksUpserted(links) => links_upserted(links),
        EngineEvent::Removed { packages, links } => removed(&packages, &links),
        EngineEvent::Reordered { list, packages } => reordered(list, packages),
        EngineEvent::Progress(ticks) => progress(&ticks),
        EngineEvent::RunStateChanged(state) => run_state_changed(state),
        EngineEvent::SettingsChanged(settings) => settings_changed(*settings),
        EngineEvent::Prompt(prompt) => prompt_opened(prompt),
        EngineEvent::PromptClosed(id) => prompt_closed(id),
        EngineEvent::Notice(notice) => notice_received(notice),
        EngineEvent::SecretStoreChanged { available } => stores().secret_store_available.set(available),
    }
}

/// Replaces everything with a fresh snapshot (at start and after a resync).
pub fn snapshot(snapshot: Snapshot) {
    let s = stores();
    s.lists.replace_all(snapshot.packages, snapshot.links);
    s.run.state.set(snapshot.run_state);
    settings_changed(snapshot.settings);
    s.notices.startup_warnings_reported(&snapshot.warnings);
    s.prompts.replace(snapshot.prompts);
    s.secret_store_available.set(snapshot.secret_store_available);
    s.totals.recompute(&s.lists, true);
}

fn packages_upserted(packages: Vec<PackageInfo>) {
    let s = stores();
    s.lists.upsert_packages(packages);
    // A package moving between lists changes what counts as queued.
    s.totals.recompute(&s.lists, false);
}

fn links_upserted(links: Vec<LinkInfo>) {
    let s = stores();
    s.lists.upsert_links(links);
    s.totals.recompute(&s.lists, false);
}

fn removed(packages: &[PackageId], links: &[LinkId]) {
    let s = stores();
    s.lists.remove(packages, links);
    s.totals.recompute(&s.lists, false);
}

fn reordered(list: ListKind, packages: Vec<PackageId>) {
    stores().lists.reorder(list, packages);
}

fn progress(ticks: &[ProgressTick]) {
    let s = stores();
    s.lists.apply_progress(ticks);
    // Once per tick, after all links of the batch: the status bar and the graph.
    s.totals.recompute(&s.lists, true);
}

fn run_state_changed(state: RunState) {
    stores().run.state.set(state);
}

fn settings_changed(settings: Settings) {
    stores().settings.engine_reported(settings);
}

fn prompt_opened(prompt: UserPrompt) {
    stores().prompts.add(prompt);
}

fn prompt_closed(id: u64) {
    stores().prompts.close(id);
}

fn notice_received(notice: Notice) {
    stores().notices.notice(notice);
}
