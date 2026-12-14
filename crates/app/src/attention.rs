//! When the hidden window comes back by itself: a question for the user (a file that
//! exists, an archive password, a plugin's question) waits in a dialog the user cannot
//! see while the window is in the tray. The when-finished countdown does the same in
//! `on_finish/control.rs`.

use std::collections::HashSet;

use ferrofetch_shared::EngineEvent;
use tauri::AppHandle;

use crate::window;

/// The questions already seen, so each one brings the window back at most once.
#[derive(Debug, Default)]
pub struct PromptAttention {
    asked: HashSet<u64>,
}

impl PromptAttention {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `event` should bring the window back, given whether it is `hidden` now.
    pub fn wants_window(&mut self, event: &EngineEvent, hidden: bool) -> bool {
        match event {
            // `insert` is true only for a question not seen before.
            EngineEvent::Prompt(prompt) => self.asked.insert(prompt.id) && hidden,
            EngineEvent::PromptClosed(id) => {
                self.asked.remove(id);
                false
            }
            _ => false,
        }
    }
}

/// The shell's copy, managed by Tauri.
#[derive(Default)]
pub struct AttentionState {
    prompts: std::sync::Mutex<PromptAttention>,
}

/// Every engine event passes here.
pub fn on_event(app: &AppHandle, event: &EngineEvent) {
    use tauri::Manager;
    let Some(state) = app.try_state::<AttentionState>() else {
        return;
    };
    let hidden = window::is_hidden(app);
    let wants = state
        .prompts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .wants_window(event, hidden);
    if wants {
        window::show(app, window::ShowBy::App);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::{PromptKind, UserPrompt};

    fn ask(id: u64) -> EngineEvent {
        EngineEvent::Prompt(UserPrompt {
            id,
            kind: PromptKind::FileExists {
                path: "C:\\dl\\a.bin".into(),
            },
        })
    }

    #[test]
    fn a_question_brings_the_hidden_window_back_once() {
        let mut attention = PromptAttention::new();
        assert!(attention.wants_window(&ask(1), true));
        // The same question again (a resend): once is enough.
        assert!(!attention.wants_window(&ask(1), true));
        // A second question while still hidden: the user hid the window again.
        assert!(attention.wants_window(&ask(2), true));
    }

    #[test]
    fn nothing_happens_while_the_window_is_visible_or_for_other_events() {
        let mut attention = PromptAttention::new();
        assert!(!attention.wants_window(&ask(1), false));
        // Seen while visible: hiding afterwards does not make it come back.
        assert!(!attention.wants_window(&ask(1), true));
        assert!(!attention.wants_window(&EngineEvent::PromptClosed(1), true));
        assert!(!attention.wants_window(
            &EngineEvent::RunStateChanged(ferrofetch_shared::RunState::Running),
            true
        ));
    }

    #[test]
    fn a_closed_question_is_forgotten() {
        let mut attention = PromptAttention::new();
        assert!(attention.wants_window(&ask(1), true));
        attention.wants_window(&EngineEvent::PromptClosed(1), true);
        assert!(attention.asked.is_empty());
    }
}
