//! Keeping the UI's settings and the engine's in step when the user changes them
//! quickly. Pure bookkeeping, no I/O: edits come in, at most one `update_settings` send
//! goes out at a time, and the engine's answers (the send's result, its
//! `SettingsChanged` echo, a snapshot) come back in.
//!
//! The engine counts every change it applies in `Settings::revision` and refuses a save
//! based on an older revision (`SETTINGS_CHANGED_MEANWHILE`). So:
//! - Nothing is edited or sent before the engine has reported its settings once: an
//!   edit before that would rebuild everything else from defaults. Such an edit is
//!   refused, not queued (the UI also keeps those controls disabled until then).
//! - What the UI shows is the newest settings the engine reported with the edits not yet
//!   confirmed applied on top. An edit that changes nothing is dropped.
//! - Sends go one at a time; a send is the newest reported settings with every waiting
//!   edit applied, carrying that revision.
//! - A refused send is built again on newer settings once the engine has reported them,
//!   at most `SETTINGS_RESEND_LIMIT` times in a row; then its edits are dropped and the
//!   caller tells the user.
//! - A send that fails otherwise drops only its own edits; later ones are sent next.
//! - A report older than one already seen is ignored; a successful send counts as the
//!   engine's report of what it saved unless a newer report already arrived.

use std::rc::Rc;

use crate::Settings;

/// How many times in a row a refused save is built again before its edits are dropped.
pub const SETTINGS_RESEND_LIMIT: u32 = 3;

/// One change the user made, kept so it can be applied again on newer settings.
pub type Edit<S> = Rc<dyn Fn(&mut S)>;

/// Settings-like values that carry the engine's revision.
pub trait Revisioned: Clone + PartialEq {
    fn revision(&self) -> u64;
    fn set_revision(&mut self, revision: u64);
}

impl Revisioned for Settings {
    fn revision(&self) -> u64 {
        self.revision
    }

    fn set_revision(&mut self, revision: u64) {
        self.revision = revision;
    }
}

struct InFlight<S> {
    sent: S,
    /// It carries the first this many edits of `pending`.
    edits: usize,
}

/// What follows a refused send.
#[derive(Debug, PartialEq)]
pub struct AfterRefusal<S> {
    /// Send this now (built on newer settings), if any.
    pub send: Option<S>,
    /// The resend limit was reached: the refused edits were dropped; tell the user.
    pub gave_up: bool,
}

pub struct SettingsSync<S> {
    /// The newest settings the engine reported; `None` until it has once.
    reported: Option<S>,
    /// Edits not yet confirmed, oldest first; the in-flight send carries a prefix.
    pending: Vec<Edit<S>>,
    in_flight: Option<InFlight<S>>,
    /// A refused send waits for a report newer than this revision before it is rebuilt.
    waiting_for_newer: Option<u64>,
    /// Refusals in a row of the edits now waiting.
    refusals: u32,
}

impl<S: Revisioned> Default for SettingsSync<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Revisioned> SettingsSync<S> {
    pub fn new() -> Self {
        Self {
            reported: None,
            pending: Vec::new(),
            in_flight: None,
            waiting_for_newer: None,
            refusals: 0,
        }
    }

    /// The engine has reported its settings at least once.
    pub fn ready(&self) -> bool {
        self.reported.is_some()
    }

    /// The newest settings the engine reported or confirmed saving; `None` before the
    /// first report. Edits not yet confirmed are not in it.
    pub fn reported(&self) -> Option<&S> {
        self.reported.as_ref()
    }

    /// What the UI shows; `None` before the first report.
    pub fn local(&self) -> Option<S> {
        let mut local = self.reported.clone()?;
        for edit in &self.pending {
            edit(&mut local);
        }
        Some(local)
    }

    /// Whether any edit is not yet confirmed by the engine.
    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Applies `edit`; returns the settings to send now. Refused (nothing changes) before
    /// the first report; dropped when it changes nothing.
    pub fn edit(&mut self, edit: Edit<S>) -> Option<S> {
        let local = self.local()?;
        let mut changed = local.clone();
        edit(&mut changed);
        if changed == local {
            return None;
        }
        self.pending.push(edit);
        self.next_send()
    }

    /// The engine reported its settings (`SettingsChanged` or a snapshot). Returns a
    /// send that was waiting for newer settings, if any.
    pub fn engine_reported(&mut self, engine: S) -> Option<S> {
        let newer = self
            .reported
            .as_ref()
            .is_none_or(|r| engine.revision() >= r.revision());
        if !newer {
            // Overtaken by a report (or a saved send) the UI already has.
            return None;
        }
        if self
            .waiting_for_newer
            .is_some_and(|r| engine.revision() > r)
        {
            self.waiting_for_newer = None;
        }
        self.reported = Some(engine);
        self.next_send()
    }

    /// The send under way was saved; returns the next send if edits are waiting.
    pub fn send_succeeded(&mut self) -> Option<S> {
        let flight = self.in_flight.take()?;
        self.pending.drain(..flight.edits);
        self.refusals = 0;
        // The engine saved exactly what was sent, one revision on. Unless a newer report
        // already arrived, that is the newest the UI knows.
        let mut saved = flight.sent;
        saved.set_revision(saved.revision() + 1);
        if self
            .reported
            .as_ref()
            .is_some_and(|r| r.revision() < saved.revision())
        {
            self.reported = Some(saved);
        }
        self.next_send()
    }

    /// The send under way was refused as based on an older revision.
    pub fn send_refused(&mut self) -> AfterRefusal<S> {
        let Some(flight) = self.in_flight.take() else {
            return AfterRefusal {
                send: None,
                gave_up: false,
            };
        };
        self.refusals += 1;
        if self.refusals >= SETTINGS_RESEND_LIMIT {
            self.pending.drain(..flight.edits);
            self.refusals = 0;
            self.waiting_for_newer = None;
            return AfterRefusal {
                send: self.next_send(),
                gave_up: true,
            };
        }
        let known = self.reported.as_ref().map_or(0, Revisioned::revision);
        if known <= flight.sent.revision() {
            // The change that made it stale has not been reported yet: wait for it, a
            // resend now would only be refused again.
            self.waiting_for_newer = Some(flight.sent.revision());
        }
        AfterRefusal {
            send: self.next_send(),
            gave_up: false,
        }
    }

    /// The send under way failed for another reason: its edits are dropped, later ones
    /// kept. Returns the next send if edits are waiting.
    pub fn send_failed(&mut self) -> Option<S> {
        let flight = self.in_flight.take()?;
        self.pending.drain(..flight.edits);
        self.refusals = 0;
        self.next_send()
    }

    /// Starts the next send when none is under way, edits are waiting, and the newest
    /// reported settings are not known to be stale.
    fn next_send(&mut self) -> Option<S> {
        if self.in_flight.is_some() || self.pending.is_empty() || self.waiting_for_newer.is_some() {
            return None;
        }
        let reported = self.reported.clone()?;
        let value = self.local()?;
        if value == reported {
            // The waiting edits cancel out: nothing to save.
            self.pending.clear();
            self.refusals = 0;
            return None;
        }
        self.in_flight = Some(InFlight {
            sent: value.clone(),
            edits: self.pending.len(),
        });
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two independent fields and a revision stand in for the settings.
    #[derive(Clone, Debug, Default, PartialEq)]
    struct S {
        revision: u64,
        theme: u8,
        language: u8,
        /// Changed only by the engine itself (a learned password, a login).
        engine_owned: u8,
    }

    impl Revisioned for S {
        fn revision(&self) -> u64 {
            self.revision
        }
        fn set_revision(&mut self, revision: u64) {
            self.revision = revision;
        }
    }

    fn s(revision: u64, theme: u8, language: u8, engine_owned: u8) -> S {
        S {
            revision,
            theme,
            language,
            engine_owned,
        }
    }

    fn theme(v: u8) -> Edit<S> {
        Rc::new(move |s: &mut S| s.theme = v)
    }

    fn language(v: u8) -> Edit<S> {
        Rc::new(move |s: &mut S| s.language = v)
    }

    fn ready_at(settings: S) -> SettingsSync<S> {
        let mut sync = SettingsSync::new();
        assert_eq!(sync.engine_reported(settings), None);
        sync
    }

    #[test]
    fn nothing_is_edited_or_sent_before_the_engine_reported_its_settings() {
        let mut sync: SettingsSync<S> = SettingsSync::new();
        assert!(!sync.ready());
        assert_eq!(sync.edit(theme(1)), None, "refused, not queued");
        assert_eq!(sync.local(), None);
        assert!(!sync.busy());
        assert_eq!(
            sync.engine_reported(s(4, 0, 0, 9)),
            None,
            "the refused edit is not sent later"
        );
        assert!(sync.ready());
        assert_eq!(sync.local(), Some(s(4, 0, 0, 9)));
    }

    #[test]
    fn two_quick_edits_send_one_at_a_time_and_the_newest_state() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        assert_eq!(sync.edit(theme(1)), Some(s(1, 1, 0, 0)));
        assert_eq!(sync.edit(theme(2)), None, "waits for the first send");
        assert_eq!(sync.edit(language(1)), None);
        assert_eq!(
            sync.local(),
            Some(s(1, 2, 1, 0)),
            "every edit shows at once"
        );
        // The first save went through (revision 2); the next send builds on it.
        assert_eq!(sync.send_succeeded(), Some(s(2, 2, 1, 0)));
        assert_eq!(sync.send_succeeded(), None);
        assert_eq!(sync.local(), Some(s(3, 2, 1, 0)));
        assert!(!sync.busy());
    }

    #[test]
    fn an_edit_that_changes_nothing_is_not_sent() {
        let mut sync = ready_at(s(1, 3, 0, 0));
        assert_eq!(sync.edit(theme(3)), None);
        assert!(!sync.busy());
        // Edits that cancel out before they are sent are not sent either.
        assert_eq!(sync.edit(theme(4)), Some(s(1, 4, 0, 0)));
        assert_eq!(sync.edit(theme(3)), None);
        assert_eq!(
            sync.send_succeeded(),
            Some(s(2, 3, 0, 0)),
            "back to 3 must reach the engine"
        );
        assert_eq!(sync.edit(language(0)), None, "no change");
    }

    #[test]
    fn a_refused_save_is_built_again_on_the_newer_settings() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        assert_eq!(sync.edit(theme(1)), Some(s(1, 1, 0, 0)));
        // The engine learned something meanwhile (revision 2); our save was based on 1.
        let after = sync.send_refused();
        assert_eq!(
            after,
            AfterRefusal {
                send: None,
                gave_up: false
            },
            "waits for the newer settings"
        );
        assert_eq!(sync.local(), Some(s(1, 1, 0, 0)), "the edit stays shown");
        assert_eq!(
            sync.engine_reported(s(2, 0, 0, 7)),
            Some(s(2, 1, 0, 7)),
            "rebased, both changes"
        );
        assert_eq!(sync.send_succeeded(), None);
        assert_eq!(sync.local(), Some(s(3, 1, 0, 7)));
        assert!(!sync.busy());
    }

    #[test]
    fn a_refusal_after_the_newer_report_resends_at_once() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        sync.edit(theme(1));
        assert_eq!(
            sync.engine_reported(s(2, 0, 0, 7)),
            None,
            "a send is under way"
        );
        assert_eq!(sync.local(), Some(s(2, 1, 0, 7)));
        assert_eq!(
            sync.send_refused(),
            AfterRefusal {
                send: Some(s(2, 1, 0, 7)),
                gave_up: false
            }
        );
    }

    #[test]
    fn the_resend_limit_drops_the_edits_and_says_so() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        assert!(sync.edit(theme(1)).is_some());
        for refusal in 1..SETTINGS_RESEND_LIMIT {
            assert_eq!(sync.send_refused().send, None);
            let newer = s(1 + u64::from(refusal), 0, 0, refusal as u8);
            assert!(sync.engine_reported(newer).is_some(), "resend {refusal}");
        }
        let after = sync.send_refused();
        assert_eq!(
            after,
            AfterRefusal {
                send: None,
                gave_up: true
            }
        );
        assert!(!sync.busy());
        assert_eq!(
            sync.local(),
            Some(s(3, 0, 0, 2)),
            "the engine's settings, without the edit"
        );
        // The count starts again for the next edit.
        assert!(sync.edit(theme(5)).is_some());
        assert_eq!(
            sync.send_refused(),
            AfterRefusal {
                send: None,
                gave_up: false
            }
        );
    }

    #[test]
    fn echo_then_newer_echo_then_result_keeps_the_newest() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        sync.edit(theme(1));
        // Our save's echo, then a change the engine made itself, then our result.
        assert_eq!(sync.engine_reported(s(2, 1, 0, 0)), None);
        assert_eq!(sync.engine_reported(s(3, 1, 0, 7)), None);
        assert_eq!(sync.send_succeeded(), None);
        assert_eq!(
            sync.local(),
            Some(s(3, 1, 0, 7)),
            "the result does not bring revision 2 back"
        );
        // A later failed send rebuilds from the newest settings, not from our old save.
        assert!(sync.edit(language(1)).is_some());
        assert_eq!(sync.send_failed(), None);
        assert_eq!(sync.local(), Some(s(3, 1, 0, 7)));
    }

    #[test]
    fn a_result_before_its_echo_shows_the_saved_value_and_an_older_report_is_ignored() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        sync.edit(theme(1));
        assert_eq!(sync.send_succeeded(), None);
        assert_eq!(
            sync.local(),
            Some(s(2, 1, 0, 0)),
            "no flicker back while the echo is on its way"
        );
        assert_eq!(sync.engine_reported(s(1, 0, 0, 0)), None);
        assert_eq!(
            sync.local(),
            Some(s(2, 1, 0, 0)),
            "an older report is ignored"
        );
        sync.engine_reported(s(2, 1, 0, 0));
        assert_eq!(sync.local(), Some(s(2, 1, 0, 0)));
    }

    #[test]
    fn a_failed_send_drops_only_its_own_edits() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        assert_eq!(sync.edit(theme(1)), Some(s(1, 1, 0, 0)));
        assert_eq!(sync.edit(language(1)), None);
        assert_eq!(sync.send_failed(), Some(s(1, 0, 1, 0)));
        assert_eq!(sync.local(), Some(s(1, 0, 1, 0)));
        assert_eq!(sync.send_succeeded(), None);
        assert!(!sync.busy());
    }

    #[test]
    fn the_confirmed_settings_leave_out_waiting_edits() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        sync.edit(theme(1));
        assert_eq!(
            sync.reported(),
            Some(&s(1, 0, 0, 0)),
            "the edit is not confirmed yet"
        );
        assert_eq!(sync.local(), Some(s(1, 1, 0, 0)));
        sync.send_succeeded();
        assert_eq!(sync.reported(), Some(&s(2, 1, 0, 0)));
        // A failed send never reaches the confirmed settings.
        sync.edit(language(1));
        sync.send_failed();
        assert_eq!(sync.reported(), Some(&s(2, 1, 0, 0)));
    }

    #[test]
    fn reports_without_edits_are_shown_as_they_are() {
        let mut sync = ready_at(s(1, 0, 0, 0));
        sync.engine_reported(s(5, 2, 2, 2));
        assert_eq!(sync.local(), Some(s(5, 2, 2, 2)));
    }
}
