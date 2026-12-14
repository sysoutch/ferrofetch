//! What showing the window does, by who asked for it. Decided here, without a window,
//! so it can be tested; `window.rs` carries it out.

/// Who wants the window shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowBy {
    /// The user did something for it (tray click, tray menu, a second launch): the
    /// window comes to the front and the page gets the keyboard.
    User,
    /// The app needs the user (a question, the when-finished countdown): the window
    /// must not take the keyboard or come in front of what the user is typing in, or
    /// keystrokes meant for another program would answer the dialog (Enter on a
    /// password field sends it).
    App,
}

/// How the window is made visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reveal {
    /// Left as it is (it can be seen already).
    Keep,
    /// Restored, shown and brought to the front.
    Front,
    /// Shown minimized and not activated: a taskbar button, nothing on top of the
    /// user's work, nothing focused. A click on it opens the window with its dialog.
    MinimizedInactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShowPlan {
    pub reveal: Reveal,
    /// Give the window and its page the keyboard.
    pub focus: bool,
    /// Ask for the user's attention through the taskbar (the button flashes).
    pub attention: bool,
}

/// The plan for showing the window; `None` once quitting has begun (the app is leaving,
/// nothing may bring its window back).
pub fn plan(by: ShowBy, hidden: bool, quitting: bool) -> Option<ShowPlan> {
    if quitting {
        return None;
    }
    Some(match by {
        ShowBy::User => ShowPlan {
            reveal: Reveal::Front,
            focus: true,
            attention: false,
        },
        ShowBy::App => ShowPlan {
            reveal: if hidden {
                Reveal::MinimizedInactive
            } else {
                Reveal::Keep
            },
            focus: false,
            attention: true,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_gets_the_window_in_front_with_the_keyboard() {
        let front = ShowPlan {
            reveal: Reveal::Front,
            focus: true,
            attention: false,
        };
        assert_eq!(plan(ShowBy::User, true, false), Some(front));
        assert_eq!(plan(ShowBy::User, false, false), Some(front));
    }

    #[test]
    fn the_app_never_takes_the_keyboard_or_the_front() {
        assert_eq!(
            plan(ShowBy::App, true, false),
            Some(ShowPlan {
                reveal: Reveal::MinimizedInactive,
                focus: false,
                attention: true
            })
        );
        // Already visible (or minimized): left where it is, the taskbar asks.
        assert_eq!(
            plan(ShowBy::App, false, false),
            Some(ShowPlan {
                reveal: Reveal::Keep,
                focus: false,
                attention: true
            })
        );
    }

    #[test]
    fn nothing_shows_the_window_once_quitting_has_begun() {
        for by in [ShowBy::User, ShowBy::App] {
            for hidden in [true, false] {
                assert_eq!(plan(by, hidden, true), None, "{by:?}, hidden {hidden}");
            }
        }
    }
}
