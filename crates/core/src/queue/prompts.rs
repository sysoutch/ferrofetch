//! Questions to the user ("the file exists: overwrite, skip, rename?") and their answers.
//! A link waiting for an answer holds no download slot.

use std::path::PathBuf;

use ferrofetch_shared::{EngineEvent, LinkId, LinkState, PromptAnswer, PromptKind, UserPrompt};

use super::actor::Actor;
use super::transfer::ExistsChoice;
use crate::constants::SKIPPED_EXISTS_REASON;

impl Actor {
    /// The link's file exists and the policy is to ask.
    pub(super) fn ask_exists(&mut self, link: LinkId, path: PathBuf) {
        let id = self.next_prompt;
        self.next_prompt += 1;
        self.prompts.insert(id, link);
        self.set_state(link, LinkState::NeedsInput { prompt_id: id });
        let kind = PromptKind::FileExists { path: path.display().to_string() };
        self.emit(EngineEvent::Prompt(UserPrompt { id, kind }));
    }

    /// Overwrite and rename queue the link with that decision for its next run; skip
    /// settles it; cancel (or an answer that does not fit) stops it.
    pub(super) fn answer_prompt(&mut self, id: u64, answer: PromptAnswer) {
        let Some(link) = self.prompts.remove(&id) else { return };
        let asked = self
            .model
            .link(link)
            .is_some_and(|l| l.state == LinkState::NeedsInput { prompt_id: id });
        if asked {
            match ExistsChoice::from_answer(&answer) {
                Some(ExistsChoice::Skip) => {
                    self.settle(link, LinkState::Skipped { reason: SKIPPED_EXISTS_REASON.into() })
                }
                Some(choice) => {
                    self.exists_answer.insert(link, choice);
                    self.set_state(link, LinkState::Queued);
                }
                None => self.set_state(link, LinkState::Stopped),
            }
        }
        self.emit(EngineEvent::PromptClosed(id));
        self.schedule();
    }

    /// Withdraws the open question about `link`, if any (it was stopped, reset or removed).
    pub(super) fn close_prompt_of(&mut self, link: LinkId) {
        let Some(LinkState::NeedsInput { prompt_id }) = self.model.link(link).map(|l| l.state.clone())
        else {
            return;
        };
        if self.prompts.remove(&prompt_id).is_some() {
            self.emit(EngineEvent::PromptClosed(prompt_id));
        }
    }
}
