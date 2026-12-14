//! Questions to the user ("the file exists: overwrite, skip, rename?", or whatever a
//! host plugin needs to know) and their answers. A link waiting for an answer holds no
//! download slot.

use std::path::PathBuf;

use ferrofetch_shared::{EngineEvent, LinkId, LinkState, PromptAnswer, PromptKind, UserPrompt};

use super::actor::Actor;
use super::transfer::ExistsChoice;
use crate::constants::SKIPPED_EXISTS_REASON;

/// What an open question is about, which decides how its answer is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptAbout {
    FileExists,
    /// The link's host plugin asked; the answer goes back to it on the next run.
    Host,
}

/// A question still waiting for its answer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OpenPrompt {
    pub link: LinkId,
    pub about: PromptAbout,
}

impl Actor {
    /// The link's file exists and the policy is to ask.
    pub(super) fn ask_exists(&mut self, link: LinkId, path: PathBuf) {
        let kind = PromptKind::FileExists { path: path.display().to_string() };
        self.ask(link, PromptAbout::FileExists, kind);
    }

    /// The link's host plugin needs the user to answer `text` before it can go on.
    pub(super) fn ask_host(&mut self, link: LinkId, text: String) {
        self.ask(link, PromptAbout::Host, PromptKind::Plugin { text });
    }

    fn ask(&mut self, link: LinkId, about: PromptAbout, kind: PromptKind) {
        let id = self.next_prompt;
        self.next_prompt += 1;
        self.prompts.insert(id, OpenPrompt { link, about });
        self.set_state(link, LinkState::NeedsInput { prompt_id: id });
        self.emit(EngineEvent::Prompt(UserPrompt { id, kind }));
    }

    /// File exists: overwrite and rename queue the link with that decision for its next
    /// run; skip settles it. Host question: a text answer queues the link and goes to the
    /// plugin on its next run. Cancel, or an answer that does not fit the question, stops it.
    pub(super) fn answer_prompt(&mut self, id: u64, answer: PromptAnswer) {
        // A password question about an archive is the extraction's own.
        let Some(answer) = self.answer_archive_prompt(id, answer) else { return };
        let Some(OpenPrompt { link, about }) = self.prompts.remove(&id) else { return };
        let asked = self
            .model
            .link(link)
            .is_some_and(|l| l.state == LinkState::NeedsInput { prompt_id: id });
        if asked {
            match (about, answer) {
                (PromptAbout::FileExists, answer) => match ExistsChoice::from_answer(&answer) {
                    Some(ExistsChoice::Skip) => {
                        self.settle(link, LinkState::Skipped { reason: SKIPPED_EXISTS_REASON.into() })
                    }
                    Some(choice) => {
                        self.exists_answer.insert(link, choice);
                        self.set_state(link, LinkState::Queued);
                    }
                    None => self.set_state(link, LinkState::Stopped),
                },
                (PromptAbout::Host, PromptAnswer::Text(text)) => {
                    self.host_answer.insert(link, text);
                    self.set_state(link, LinkState::Queued);
                }
                (PromptAbout::Host, _) => {
                    self.host_answer.remove(&link);
                    self.set_state(link, LinkState::Stopped);
                }
            }
        }
        self.emit(EngineEvent::PromptClosed(id));
        self.schedule();
    }

    /// Withdraws the open question about `link`, if any (it was stopped, reset or removed).
    pub(super) fn close_prompt_of(&mut self, link: LinkId) {
        if let Some(prompt_id) = self.open_prompt_of(link) {
            self.prompts.remove(&prompt_id);
            self.emit(EngineEvent::PromptClosed(prompt_id));
        }
    }

    /// The id of the question `link` is waiting on, if it is waiting on one.
    pub(super) fn open_prompt_of(&self, link: LinkId) -> Option<u64> {
        let Some(LinkState::NeedsInput { prompt_id }) = self.model.link(link).map(|l| &l.state) else {
            return None;
        };
        self.prompts.contains_key(prompt_id).then_some(*prompt_id)
    }

    /// Whether `link` waits on a "file exists" question (which a change of place voids).
    pub(super) fn asks_about_file(&self, link: LinkId) -> bool {
        self.open_prompt_of(link)
            .and_then(|id| self.prompts.get(&id))
            .is_some_and(|p| p.about == PromptAbout::FileExists)
    }
}
