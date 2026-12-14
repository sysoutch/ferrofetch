//! After the app showed the window without the keyboard (a question, the countdown),
//! the page is owed the keyboard the next time the user activates the window (a click
//! on its taskbar button). Paid once: giving the page the keyboard makes the window
//! report focus again, and answering every such report would loop (seen in the real
//! app: the window's thread ran hot and could no longer be hidden).

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Default)]
pub struct FocusDebt {
    owed: AtomicBool,
}

impl FocusDebt {
    pub const fn new() -> Self {
        Self {
            owed: AtomicBool::new(false),
        }
    }

    /// The window was shown without giving the page the keyboard.
    pub fn owe(&self) {
        self.owed.store(true, Ordering::SeqCst);
    }

    /// The window was focused (`true`) or lost focus; true when the page should get the
    /// keyboard now.
    pub fn on_focused(&self, focused: bool) -> bool {
        // Only a gain of focus pays, and only once: the swap clears what was owed.
        focused && self.owed.swap(false, Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gets_the_keyboard_once_after_an_inactive_show() {
        let debt = FocusDebt::new();
        assert!(!debt.on_focused(true), "nothing owed yet");
        debt.owe();
        assert!(!debt.on_focused(false), "losing focus pays nothing");
        assert!(debt.on_focused(true), "the user activated the window");
        // Giving the page the keyboard makes the window report focus again: no loop.
        assert!(!debt.on_focused(true));
        assert!(!debt.on_focused(false));
        assert!(!debt.on_focused(true));
    }
}
