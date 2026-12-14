//! The questions the UI shows, oldest first. A question leaves when the engine closes
//! it, when an answer to it was accepted, or when a snapshot no longer lists it; a
//! snapshot also brings back any whose `Prompt` event was missed.

use crate::UserPrompt;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenPrompts {
    list: Vec<UserPrompt>,
}

impl OpenPrompts {
    pub fn new() -> Self {
        Self::default()
    }

    /// The one to show now.
    pub fn first(&self) -> Option<&UserPrompt> {
        self.list.first()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// A `Prompt` event. Returns whether anything changed (an event replayed after a
    /// snapshot that already listed it changes nothing).
    pub fn opened(&mut self, prompt: UserPrompt) -> bool {
        if self.list.iter().any(|p| p.id == prompt.id) {
            return false;
        }
        self.list.push(prompt);
        true
    }

    /// A `PromptClosed` event, or an accepted answer. Returns whether anything changed.
    pub fn closed(&mut self, id: u64) -> bool {
        let before = self.list.len();
        self.list.retain(|p| p.id != id);
        self.list.len() != before
    }

    /// A snapshot's list replaces this one. Returns whether anything changed.
    pub fn replace(&mut self, from_snapshot: Vec<UserPrompt>) -> bool {
        if self.list == from_snapshot {
            return false;
        }
        self.list = from_snapshot;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PromptKind;

    fn prompt(id: u64) -> UserPrompt {
        UserPrompt {
            id,
            kind: PromptKind::Plugin {
                text: format!("question {id}"),
            },
        }
    }

    #[test]
    fn opened_once_shown_oldest_first() {
        let mut open = OpenPrompts::new();
        assert!(open.opened(prompt(2)));
        assert!(open.opened(prompt(5)));
        assert!(!open.opened(prompt(2)), "a replayed event adds nothing");
        assert_eq!(open.len(), 2);
        assert_eq!(open.first(), Some(&prompt(2)));
    }

    #[test]
    fn closed_by_event_or_answer_and_twice_is_harmless() {
        let mut open = OpenPrompts::new();
        open.opened(prompt(1));
        open.opened(prompt(2));
        assert!(open.closed(1), "answer accepted");
        assert!(
            !open.closed(1),
            "the engine's PromptClosed afterwards is a no-op"
        );
        assert!(!open.closed(9), "unknown id");
        assert_eq!(open.first(), Some(&prompt(2)));
    }

    #[test]
    fn a_snapshot_brings_missed_questions_and_drops_closed_ones() {
        let mut open = OpenPrompts::new();
        open.opened(prompt(1));
        // Missed meanwhile: 1 was closed, 3 was asked.
        assert!(open.replace(vec![prompt(3)]));
        assert_eq!(open.first(), Some(&prompt(3)));
        assert_eq!(open.len(), 1);
        assert!(!open.replace(vec![prompt(3)]));
        assert!(open.replace(Vec::new()));
        assert!(open.is_empty());
    }
}
