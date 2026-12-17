//! Running and stopping: the global run state and the per-link actions that start,
//! stop, reset, retry or remove links, with the slot and file bookkeeping each needs.

use std::collections::HashSet;
use std::path::PathBuf;

use ferrofetch_shared::{LinkId, LinkState, ListKind, RemoveMode, RunState, Selection};

use super::actor::{Actor, Doomed, Intent};
use super::Reply;
use crate::transfer::tool::tool_work_dir;
use crate::transfer::{part_path_for, state_path_for};

impl Actor {
    /// Turns every `Stopped` link of the Downloads list back into `Queued` and runs.
    pub(super) fn start(&mut self) {
        let stopped: Vec<LinkId> = self
            .model
            .links_in(ListKind::Downloads)
            .filter(|l| l.state == LinkState::Stopped)
            .map(|l| l.id)
            .collect();
        for id in stopped {
            self.set_state(id, LinkState::Queued);
        }
        if self.run_state == RunState::Stopped {
            self.started_any = false;
        }
        self.set_run_state(RunState::Running);
        self.schedule();
    }

    /// Starts the run for links that have just arrived (auto start), without the user
    /// pressing Start: a stopped run begins, a paused or ending one is left as the user
    /// set it, and links stopped by hand stay stopped. Only `start` wakes those.
    pub(super) fn run_for_arrivals(&mut self) {
        if self.run_state == RunState::Stopped {
            self.started_any = false;
            self.set_run_state(RunState::Running);
        }
        self.schedule();
    }

    /// Cancels every transfer and every retry wait; those links go back to `Queued` and
    /// keep their `.part`. Answers once the transfers have ended.
    pub(super) fn stop(&mut self, reply: Reply) {
        let running: Vec<LinkId> = self.running.keys().copied().collect();
        let waiting: Vec<LinkId> = self.waiting.keys().copied().collect();
        self.stop_runs(&running, Intent::Requeue, LinkState::Queued);
        for id in waiting {
            self.drop_wait(id);
            self.set_state(id, LinkState::Queued);
        }
        self.set_run_state(RunState::Stopped);
        self.after_ended(&running, Vec::new(), Vec::new(), Some(reply));
    }

    /// Cancels the runs of `ids` that are running and gives those links `state`.
    pub(super) fn stop_runs(&mut self, ids: &[LinkId], intent: Intent, state: LinkState) {
        for id in ids {
            if self.cancel_run(*id, intent) {
                self.set_state_after_cancel(*id, state.clone());
            }
        }
    }

    /// The state of a link whose run was just cancelled for another reason than a hand
    /// stop (a global stop, a move of its files, being disabled, shutdown). A link the
    /// user stopped by hand whose transfer is still ending is `Stopped` already and
    /// stays so: only Start, Force start or Retry end a hand stop.
    pub(super) fn set_state_after_cancel(&mut self, id: LinkId, state: LinkState) {
        if self.model.link(id).is_some_and(|l| l.state == LinkState::Stopped) {
            return;
        }
        self.set_state(id, state);
    }

    /// Pause keeps transfers alive at a trickle; it only means something while running.
    pub(super) fn set_paused(&mut self, paused: bool) {
        match (paused, self.run_state) {
            (true, RunState::Running) => self.set_run_state(RunState::Paused),
            (false, RunState::Paused) => self.set_run_state(RunState::Running),
            _ => {}
        }
    }

    pub(super) fn stop_after_current(&mut self, on: bool) {
        match (on, self.run_state) {
            (true, RunState::Running | RunState::Paused) => {
                self.set_run_state(RunState::StoppingAfterCurrent)
            }
            (false, RunState::StoppingAfterCurrent) => self.set_run_state(RunState::Running),
            _ => {}
        }
        self.schedule();
    }

    /// Starts the selected links of the Downloads list now, whatever the limits and the
    /// run state. Finished links, links already running and links whose file another
    /// transfer is writing are left alone.
    pub(super) fn force_start(&mut self, sel: Selection) {
        for id in self.model.expand(&sel) {
            let Some(link) = self.model.link(id) else { continue };
            let in_downloads =
                self.model.package(link.package_id).is_some_and(|p| p.list == ListKind::Downloads);
            if !in_downloads
                || link.state == LinkState::Finished
                || self.running.contains_key(&id)
                || self.holds.link_held(id)
                || self.target_in_use(id)
            {
                continue;
            }
            self.close_prompt_of(id);
            self.waiting.remove(&id);
            self.start_transfer(id, true);
        }
        self.schedule();
    }

    /// Stops the selected links by hand: `Stopped` until `start`, `force_start` or
    /// `retry` touches them. Answers once their transfers have ended.
    pub(super) fn stop_items(&mut self, sel: Selection, reply: Reply) {
        let ids = self.model.expand(&sel);
        let mut running = Vec::new();
        for &id in &ids {
            let Some(state) = self.model.link(id).map(|l| l.state.clone()) else { continue };
            if !is_active(&state) {
                continue;
            }
            self.close_prompt_of(id);
            self.drop_wait(id);
            self.exists_answer.remove(&id);
            self.host_answer.remove(&id);
            if self.cancel_run(id, Intent::Stop) {
                running.push(id);
            }
            self.set_state(id, LinkState::Stopped);
        }
        self.after_ended(&running, Vec::new(), Vec::new(), Some(reply));
        self.schedule();
    }

    /// The targets among those of `ids` where a link outside `ids` is running or holds
    /// a partial download. Two links can name the same file (same folder, same name);
    /// they never run together, so the `.part` there is the other link's, and acting
    /// on `ids` must not delete it. Known from the model alone: a `.part` records no
    /// owner, and its state file's URL is the resolved one, not the link's.
    pub(super) fn foreign_partials(&self, ids: &[LinkId]) -> HashSet<PathBuf> {
        let acted_on: HashSet<LinkId> = ids.iter().copied().collect();
        self.model.partial_targets(&acted_on, |id| self.running.contains_key(&id))
    }

    /// Back to `Queued` from scratch: the transfer is cancelled and `.part`, its state, the
    /// tool's work folder and (for a finished link) the file are deleted before the link
    /// may run again.
    pub(super) fn reset(&mut self, sel: Selection, reply: Reply) {
        let ids = self.model.expand(&sel);
        let foreign = self.foreign_partials(&ids);
        let mut running = Vec::new();
        let mut delete = Vec::new();
        for &id in &ids {
            let Some(target) = self.model.target_of(id) else { continue };
            let finished = self.model.owns_finished_file(id);
            self.close_prompt_of(id);
            self.drop_wait(id);
            self.exists_answer.remove(&id);
            self.host_answer.remove(&id);
            self.forget_unpacked(id);
            if self.cancel_run(id, Intent::Discard) {
                running.push(id);
            }
            if !foreign.contains(&target) {
                delete.push((id, Doomed::File(part_path_for(&target))));
                delete.push((id, Doomed::File(state_path_for(&target))));
            }
            // The tool's partial files are the link's alone (the folder is named after
            // it): starting from scratch means without them.
            delete.push((id, Doomed::ToolWork(tool_work_dir(&target, id))));
            if finished {
                delete.push((id, Doomed::File(target)));
            }
            self.holds.hold_link(id);
            if let Some(link) = self.model.link_mut(id) {
                link.state = LinkState::Queued;
                link.bytes_loaded = 0;
                link.finished_at = None;
                link.speed_bps = 0;
                link.eta_secs = None;
                link.connections = 0;
            }
            self.touch_link(id);
        }
        self.after_ended(&running, delete, ids, Some(reply));
    }

    /// `Failed` and `Skipped` links go back to `Queued`; a `.part` is kept for resuming.
    pub(super) fn retry(&mut self, sel: Selection) {
        for id in self.model.expand(&sel) {
            let again = self
                .model
                .link(id)
                .is_some_and(|l| matches!(l.state, LinkState::Failed { .. } | LinkState::Skipped { .. }));
            if again {
                self.drop_wait(id);
                self.set_state(id, LinkState::Queued);
            }
        }
        self.schedule();
    }

    /// Takes the selected links (and whole selected packages) out of the lists. Once
    /// their transfers have ended, the tool's work folders are deleted, and with
    /// `WithFiles` also `.part`, its state and finished files. A package left without
    /// links goes too. Answers when all that is done.
    pub(super) fn remove(&mut self, sel: Selection, mode: RemoveMode, reply: Reply) {
        let ids = self.model.expand(&sel);
        let foreign = match mode {
            RemoveMode::WithFiles => self.foreign_partials(&ids),
            _ => HashSet::new(),
        };
        let mut running = Vec::new();
        let mut delete = Vec::new();
        let mut touched = HashSet::new();
        for &id in &ids {
            let Some(target) = self.model.target_of(id) else { continue };
            let finished = self.model.owns_finished_file(id);
            self.close_prompt_of(id);
            self.drop_wait(id);
            self.exists_answer.remove(&id);
            self.host_answer.remove(&id);
            // A check or deep scan of it ends here; its report would find no link.
            self.grabber.cancel(id);
            if self.cancel_run(id, Intent::Discard) {
                running.push(id);
            }
            // Whatever the mode and list, the tool's partial files go: nothing else
            // would ever use or remove them once the link is gone (a link that ran can
            // have been moved into a Grabber package). Off the runtime, and cheap when
            // there is none.
            delete.push((id, Doomed::ToolWork(tool_work_dir(&target, id))));
            if mode == RemoveMode::WithFiles {
                if !foreign.contains(&target) {
                    delete.push((id, Doomed::File(part_path_for(&target))));
                    delete.push((id, Doomed::File(state_path_for(&target))));
                }
                if finished {
                    delete.push((id, Doomed::File(target)));
                }
            }
            if let Some(link) = self.model.remove_link(id) {
                touched.insert(link.package_id);
                self.forget_link(id);
            }
        }
        let mut packages: Vec<_> = self.model.selected_packages(&sel.packages);
        packages.extend(touched);
        for pid in packages {
            let Some(p) = self.model.package(pid) else { continue };
            if p.links.is_empty() || sel.packages.contains(&pid) {
                self.drop_package(pid);
            } else {
                self.touch_package(pid);
                // The removed link may have been all that kept it from being complete.
                self.affect(pid);
            }
        }
        self.after_ended(&running, delete, Vec::new(), Some(reply));
        self.schedule();
    }

    /// Disabled links are passed over by the scheduler; disabling a running link stops it
    /// and puts it back in the queue.
    pub(super) fn set_enabled(&mut self, sel: Selection, enabled: bool, reply: Reply) {
        let ids = self.model.expand(&sel);
        let mut running = Vec::new();
        for &id in &ids {
            if let Some(link) = self.model.link_mut(id) {
                // A finished file joins the enabled ones: something new to announce.
                let arrived = enabled && !link.enabled && link.state == LinkState::Finished;
                link.enabled = enabled;
                let package = link.package_id;
                self.touch_link(id);
                if arrived {
                    self.unannounce(package);
                }
                self.affect(package);
            }
            if !enabled && self.cancel_run(id, Intent::Requeue) {
                running.push(id);
                self.set_state_after_cancel(id, LinkState::Queued);
            }
        }
        self.after_ended(&running, Vec::new(), Vec::new(), Some(reply));
        self.schedule();
    }
}

/// States a hand stop applies to: anything still on its way to an end state.
fn is_active(state: &LinkState) -> bool {
    matches!(
        state,
        LinkState::Queued
            | LinkState::Checking
            | LinkState::Downloading
            | LinkState::Waiting { .. }
            | LinkState::NeedsInput { .. }
    )
}
