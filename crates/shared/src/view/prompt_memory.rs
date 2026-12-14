//! What the window remembers about the engine's questions until it closes: a
//! file-exists answer the user chose for the rest of the session (later file-exists
//! questions are answered with it at once, without showing), and which archive the
//! last answered question gave a password for, so a password question for the same
//! archive right after it can say that the password did not fit. Nothing here is
//! stored; a password itself is never kept, only the archive's name.

use crate::{PromptAnswer, PromptKind, UserPrompt};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptMemory {
    /// The file-exists answer for the rest of the session.
    file_exists: Option<PromptAnswer>,
    /// Whether the user has been told that it was used without asking.
    announced: bool,
    /// The archive the last question the user answered gave a password for.
    password_for: Option<String>,
}

impl PromptMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// The user answered `prompt` with `answer`; `for_session` is the file-exists
    /// question's "use this answer for the rest of this session".
    pub fn answered(&mut self, prompt: &UserPrompt, answer: &PromptAnswer, for_session: bool) {
        let keeps = matches!(
            answer,
            PromptAnswer::Overwrite | PromptAnswer::Skip | PromptAnswer::Rename
        );
        if for_session && keeps && matches!(prompt.kind, PromptKind::FileExists { .. }) {
            self.file_exists = Some(answer.clone());
            self.announced = false;
        }
        self.password_for = match (&prompt.kind, answer) {
            (PromptKind::ArchivePassword { archive }, PromptAnswer::Password(_)) => {
                Some(archive.clone())
            }
            _ => None,
        };
    }

    /// The answer to send at once instead of showing `prompt`, if the session has one.
    pub fn automatic(&self, prompt: &UserPrompt) -> Option<PromptAnswer> {
        match prompt.kind {
            PromptKind::FileExists { .. } => self.file_exists.clone(),
            _ => None,
        }
    }

    /// The session answer was just used without showing the question. True the first
    /// time since it was chosen (the user is told then, and can take it back).
    pub fn applied_silently(&mut self) -> bool {
        !std::mem::replace(&mut self.announced, true)
    }

    /// Whether a session file-exists answer is in force.
    pub fn file_exists_answer(&self) -> Option<&PromptAnswer> {
        self.file_exists.as_ref()
    }

    /// File-exists questions are shown again.
    pub fn forget_file_exists(&mut self) {
        self.file_exists = None;
        self.announced = false;
    }

    /// Whether `prompt` asks again for the archive the last answered question gave a
    /// password for: that password did not fit.
    pub fn password_did_not_fit(&self, prompt: &UserPrompt) -> bool {
        match &prompt.kind {
            PromptKind::ArchivePassword { archive } => {
                self.password_for.as_deref() == Some(archive.as_str())
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exists(id: u64) -> UserPrompt {
        UserPrompt {
            id,
            kind: PromptKind::FileExists {
                path: format!("C:/dl/file{id}.bin"),
            },
        }
    }

    fn password(id: u64, archive: &str) -> UserPrompt {
        UserPrompt {
            id,
            kind: PromptKind::ArchivePassword {
                archive: archive.into(),
            },
        }
    }

    fn plugin(id: u64) -> UserPrompt {
        UserPrompt {
            id,
            kind: PromptKind::Plugin {
                text: "Which mirror?".into(),
            },
        }
    }

    #[test]
    fn a_session_answer_answers_later_file_questions() {
        let mut m = PromptMemory::new();
        // Answered without the box: nothing is remembered.
        m.answered(&exists(1), &PromptAnswer::Skip, false);
        assert_eq!(m.automatic(&exists(2)), None);
        // With the box: later file-exists questions get the same answer.
        m.answered(&exists(2), &PromptAnswer::Rename, true);
        assert_eq!(m.file_exists_answer(), Some(&PromptAnswer::Rename));
        assert_eq!(m.automatic(&exists(3)), Some(PromptAnswer::Rename));
        // Only file-exists questions.
        assert_eq!(m.automatic(&password(4, "a.rar")), None);
        assert_eq!(m.automatic(&plugin(5)), None);
        // The user is told the first time only.
        assert!(m.applied_silently());
        assert!(!m.applied_silently());
        // Taken back: asked again.
        m.forget_file_exists();
        assert_eq!(m.automatic(&exists(6)), None);
        assert_eq!(m.file_exists_answer(), None);
        // Chosen anew: told again the first time.
        m.answered(&exists(6), &PromptAnswer::Overwrite, true);
        assert_eq!(m.automatic(&exists(7)), Some(PromptAnswer::Overwrite));
        assert!(m.applied_silently());
        // Cancel is never kept for the session, and the box does nothing elsewhere.
        let mut m = PromptMemory::new();
        m.answered(&exists(1), &PromptAnswer::Cancel, true);
        m.answered(&plugin(2), &PromptAnswer::Text("eu".into()), true);
        assert_eq!(m.automatic(&exists(3)), None);
    }

    #[test]
    fn a_password_asked_again_did_not_fit() {
        let mut m = PromptMemory::new();
        let first = password(1, "photos.part1.rar");
        assert!(!m.password_did_not_fit(&first));
        m.answered(&first, &PromptAnswer::Password("secret".into()), false);
        // The same archive right after: the password did not fit.
        assert!(m.password_did_not_fit(&password(2, "photos.part1.rar")));
        // Another archive: a new question.
        assert!(!m.password_did_not_fit(&password(3, "other.rar")));
        // After a cancel, asking again is not about a wrong password.
        m.answered(
            &password(2, "photos.part1.rar"),
            &PromptAnswer::Cancel,
            false,
        );
        assert!(!m.password_did_not_fit(&password(4, "photos.part1.rar")));
        // Another question answered in between: no longer "right after".
        m.answered(&first, &PromptAnswer::Password("secret".into()), false);
        m.answered(&plugin(5), &PromptAnswer::Text("eu".into()), false);
        assert!(!m.password_did_not_fit(&password(6, "photos.part1.rar")));
        // The memory holds the archive's name, never the password.
        m.answered(&first, &PromptAnswer::Password("secret".into()), false);
        assert!(!format!("{m:?}").contains("secret"));
    }
}
