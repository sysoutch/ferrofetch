//! The tray menu's entries: their ids (how a click is recognised) and their texts in
//! each language. Built and kept up to date by `tray.rs`.

use ferrofetch_shared::Language;

/// One entry of the tray menu, in menu order (separators are added by `tray.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    ShowHide,
    Start,
    Pause,
    Stop,
    SpeedLimit,
    Quit,
}

impl Entry {
    pub const ALL: [Entry; 6] = [
        Entry::ShowHide,
        Entry::Start,
        Entry::Pause,
        Entry::Stop,
        Entry::SpeedLimit,
        Entry::Quit,
    ];

    /// The menu id of the entry.
    pub fn id(self) -> &'static str {
        match self {
            Entry::ShowHide => "tray-show-hide",
            Entry::Start => "tray-start",
            Entry::Pause => "tray-pause",
            Entry::Stop => "tray-stop",
            Entry::SpeedLimit => "tray-speed-limit",
            Entry::Quit => "tray-quit",
        }
    }

    /// The entry a menu id names, if any.
    pub fn from_id(id: &str) -> Option<Entry> {
        Entry::ALL.into_iter().find(|e| e.id() == id)
    }

    /// The entry's text in `language`.
    pub fn label(self, language: Language) -> &'static str {
        // The same words as the window's toolbar and settings, so both read alike.
        match language {
            Language::En => match self {
                Entry::ShowHide => "Show or hide Ferrofetch",
                Entry::Start => "Start downloads",
                Entry::Pause => "Pause downloads",
                Entry::Stop => "Stop downloads",
                Entry::SpeedLimit => "Speed limit",
                Entry::Quit => "Quit Ferrofetch",
            },
            Language::De => match self {
                Entry::ShowHide => "Ferrofetch zeigen oder verbergen",
                Entry::Start => "Downloads starten",
                Entry::Pause => "Downloads pausieren",
                Entry::Stop => "Downloads stoppen",
                Entry::SpeedLimit => "Tempolimit",
                Entry::Quit => "Ferrofetch beenden",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tray_menu_ids_are_unique() {
        let ids: HashSet<&str> = Entry::ALL.iter().map(|e| e.id()).collect();
        assert_eq!(ids.len(), Entry::ALL.len());
        assert!(ids.iter().all(|id| !id.is_empty()));
        for entry in Entry::ALL {
            assert_eq!(Entry::from_id(entry.id()), Some(entry));
        }
        assert_eq!(Entry::from_id("not-an-entry"), None);
    }

    #[test]
    fn every_entry_has_a_text_in_every_language() {
        for language in Language::ALL {
            let labels: HashSet<&str> = Entry::ALL.iter().map(|e| e.label(language)).collect();
            assert_eq!(labels.len(), Entry::ALL.len(), "{language:?}: texts differ");
            assert!(labels.iter().all(|l| !l.trim().is_empty()), "{language:?}");
        }
        assert_ne!(
            Entry::Quit.label(Language::En),
            Entry::Quit.label(Language::De)
        );
    }
}
