//! Keeping the UI's settings and the engine's in step when the user changes them
//! quickly. Pure bookkeeping, no I/O: edits come in, at most one `update_settings` send
//! goes out at a time, and the engine's answers (the send's result and its
//! `SettingsChanged` echo) come back in.
//!
//! Rules:
//! - An edit applies at once to what the UI shows.
//! - Sends go strictly one at a time; edits made while one is under way wait, and the
//!   next send carries all of them (the newest state, never an older one).
//! - An echo of a value this side sent is not news: it never reverts a newer local edit,
//!   and an echo of an older send that arrives late is ignored.
//! - Any other echo is a change made by the engine itself (for example a remembered
//!   archive password). It becomes the new base and the local edits not yet confirmed
//!   are applied on top of it again; with none pending the UI simply shows it.
//! - A failed send undoes only the edits it carried; later edits stay and are sent next.

use std::collections::VecDeque;
use std::rc::Rc;

/// Sends whose echo is still expected, at most; older ones are forgotten.
const MAX_AWAITING_ECHOES: usize = 16;

/// One change the user made, kept so it can be applied again on a new base.
pub type Edit<S> = Rc<dyn Fn(&mut S)>;

pub struct SettingsSync<S> {
    /// What the engine is known to hold.
    confirmed: S,
    /// What the UI shows: `confirmed` with the unconfirmed edits applied.
    local: S,
    /// The send under way: the value sent and the edits it carries.
    in_flight: Option<(S, Vec<Edit<S>>)>,
    /// Edits made since, waiting for the next send.
    pending: Vec<Edit<S>>,
    /// Values sent whose `SettingsChanged` echo has not come back yet, oldest first.
    awaiting_echo: VecDeque<S>,
}

impl<S: Clone + PartialEq> SettingsSync<S> {
    pub fn new(initial: S) -> Self {
        Self {
            confirmed: initial.clone(),
            local: initial,
            in_flight: None,
            pending: Vec::new(),
            awaiting_echo: VecDeque::new(),
        }
    }

    /// What the UI shows.
    pub fn local(&self) -> &S {
        &self.local
    }

    /// Whether any edit is not yet confirmed by the engine.
    pub fn busy(&self) -> bool {
        self.in_flight.is_some() || !self.pending.is_empty()
    }

    /// Applies `edit`; returns the settings to send now, or `None` when a send is under
    /// way (this edit then rides along with the next one).
    pub fn edit(&mut self, edit: Edit<S>) -> Option<S> {
        edit(&mut self.local);
        self.pending.push(edit);
        self.next_send()
    }

    /// The send under way succeeded; returns the next send if edits are waiting.
    pub fn send_succeeded(&mut self) -> Option<S> {
        if let Some((sent, _)) = self.in_flight.take() {
            self.confirmed = sent;
        }
        self.next_send()
    }

    /// The send under way failed: its edits are undone, later ones kept. Returns the
    /// next send if edits are waiting.
    pub fn send_failed(&mut self) -> Option<S> {
        if let Some((sent, _)) = self.in_flight.take() {
            // It never reached the engine, so no echo of it will come.
            if let Some(pos) = self.awaiting_echo.iter().rposition(|v| *v == sent) {
                self.awaiting_echo.remove(pos);
            }
        }
        self.rebuild_local();
        self.next_send()
    }

    /// The engine reported its settings (`SettingsChanged`, or a snapshot).
    pub fn engine_reported(&mut self, engine: S) {
        if let Some(pos) = self.awaiting_echo.iter().position(|v| *v == engine) {
            let newest = pos + 1 == self.awaiting_echo.len();
            self.awaiting_echo.drain(..=pos);
            if newest {
                // Our latest send arrived: the engine holds it.
                self.confirmed = engine;
                self.rebuild_local();
            }
            // An older send's echo, overtaken by a newer send: not news.
            return;
        }
        // A change the engine made itself: the new base, unconfirmed edits on top.
        self.confirmed = engine;
        self.rebuild_local();
    }

    /// Starts the next send when none is under way and edits are waiting.
    fn next_send(&mut self) -> Option<S> {
        if self.in_flight.is_some() || self.pending.is_empty() {
            return None;
        }
        let edits = std::mem::take(&mut self.pending);
        let value = self.local.clone();
        self.awaiting_echo.push_back(value.clone());
        // The engine echoes every send; this only bounds memory if one goes missing.
        while self.awaiting_echo.len() > MAX_AWAITING_ECHOES {
            self.awaiting_echo.pop_front();
        }
        self.in_flight = Some((value.clone(), edits));
        Some(value)
    }

    /// `local` is the engine's value with every unconfirmed edit applied, in order.
    fn rebuild_local(&mut self) {
        let mut local = self.confirmed.clone();
        if let Some((_, edits)) = &self.in_flight {
            for edit in edits {
                edit(&mut local);
            }
        }
        for edit in &self.pending {
            edit(&mut local);
        }
        self.local = local;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two independent fields stand in for the settings.
    #[derive(Clone, Debug, Default, PartialEq)]
    struct S {
        theme: u8,
        language: u8,
        extra: u8,
    }

    fn theme(v: u8) -> Edit<S> {
        Rc::new(move |s: &mut S| s.theme = v)
    }

    fn language(v: u8) -> Edit<S> {
        Rc::new(move |s: &mut S| s.language = v)
    }

    fn s(theme: u8, language: u8, extra: u8) -> S {
        S {
            theme,
            language,
            extra,
        }
    }

    #[test]
    fn two_quick_edits_send_one_at_a_time_and_the_newest_state() {
        let mut sync = SettingsSync::new(S::default());
        assert_eq!(sync.edit(theme(1)), Some(s(1, 0, 0)));
        assert_eq!(sync.edit(theme(2)), None, "waits for the first send");
        assert_eq!(sync.edit(language(1)), None);
        assert_eq!(sync.local(), &s(2, 1, 0), "every edit shows at once");
        assert_eq!(
            sync.send_succeeded(),
            Some(s(2, 1, 0)),
            "one send, newest state"
        );
        assert_eq!(sync.send_succeeded(), None);
        assert!(!sync.busy());
    }

    #[test]
    fn an_echo_between_two_edits_does_not_revert_the_newer_one() {
        let mut sync = SettingsSync::new(S::default());
        assert_eq!(sync.edit(theme(1)), Some(s(1, 0, 0)));
        assert_eq!(sync.edit(theme(2)), None);
        sync.engine_reported(s(1, 0, 0));
        assert_eq!(
            sync.local(),
            &s(2, 0, 0),
            "the echo of the first send is not news"
        );
        assert_eq!(sync.send_succeeded(), Some(s(2, 0, 0)));
        sync.engine_reported(s(2, 0, 0));
        assert_eq!(sync.send_succeeded(), None);
        assert_eq!(sync.local(), &s(2, 0, 0));
    }

    #[test]
    fn answers_arriving_out_of_order_never_bring_an_older_state_back() {
        let mut sync = SettingsSync::new(S::default());
        sync.edit(theme(1));
        sync.edit(theme(2));
        // The first send's result comes before its echo; the second goes out.
        assert_eq!(sync.send_succeeded(), Some(s(2, 0, 0)));
        assert_eq!(sync.send_succeeded(), None);
        // Only now the echoes come (the event stream keeps the engine's order, but it
        // is not ordered with the command results): the first send's echo is late.
        sync.engine_reported(s(1, 0, 0));
        assert_eq!(
            sync.local(),
            &s(2, 0, 0),
            "a late echo of an older send is ignored"
        );
        sync.engine_reported(s(2, 0, 0));
        assert_eq!(sync.local(), &s(2, 0, 0));
        assert!(!sync.busy());
    }

    #[test]
    fn a_failed_send_undoes_only_its_own_edits() {
        let mut sync = SettingsSync::new(S::default());
        assert_eq!(sync.edit(theme(1)), Some(s(1, 0, 0)));
        assert_eq!(sync.edit(language(1)), None);
        // The theme send fails: the theme goes back, the language edit is sent.
        assert_eq!(sync.send_failed(), Some(s(0, 1, 0)));
        assert_eq!(sync.local(), &s(0, 1, 0));
        assert_eq!(sync.send_succeeded(), None);
        sync.engine_reported(s(0, 1, 0));
        assert_eq!(sync.local(), &s(0, 1, 0));
        assert!(!sync.busy());
    }

    #[test]
    fn a_failed_send_with_nothing_pending_goes_back_to_the_engine_state() {
        let mut sync = SettingsSync::new(s(3, 0, 0));
        sync.edit(theme(1));
        assert_eq!(sync.send_failed(), None);
        assert_eq!(sync.local(), &s(3, 0, 0));
        assert!(!sync.busy());
    }

    #[test]
    fn an_engine_change_is_adopted_and_unconfirmed_edits_stay_on_top() {
        let mut sync = SettingsSync::new(S::default());
        sync.edit(theme(1));
        // The engine changed something of its own meanwhile.
        sync.engine_reported(s(0, 0, 7));
        assert_eq!(sync.local(), &s(1, 0, 7));
        assert_eq!(sync.send_succeeded(), None);
        // With nothing pending the engine's value is shown as it is.
        sync.engine_reported(s(5, 5, 5));
        assert_eq!(sync.local(), &s(5, 5, 5));
    }

    #[test]
    fn without_edits_every_report_is_shown() {
        let mut sync = SettingsSync::new(S::default());
        sync.engine_reported(s(1, 2, 3));
        assert_eq!(sync.local(), &s(1, 2, 3));
        sync.engine_reported(s(0, 0, 0));
        assert_eq!(sync.local(), &s(0, 0, 0));
    }
}
