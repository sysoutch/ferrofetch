//! What showing the window does, by who asked for it. Decided here, without a window,
//! so it can be tested; `window.rs` carries it out.

/// Who wants the window shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowBy {
    /// The user did something for it (tray click, tray menu, a second launch): the
    /// window comes to the front and the page gets the keyboard.
    User,
    /// The app has a question (a file that exists, a password): the window must not
    /// take the keyboard or come in front of what the user is typing in, or keystrokes
    /// meant for another program would answer it (Enter on a password field sends it).
    App,
    /// A warning the user must not miss (the countdown before Sleep or Shutdown): the
    /// window comes up at its normal size on top of the others, still without taking
    /// the keyboard, and the taskbar asks urgently.
    Warning,
}

/// How the window can be seen now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// In the tray: not shown at all.
    Hidden,
    /// A taskbar button only.
    Minimized,
    /// Open on the screen (perhaps behind other windows).
    Open,
}

/// How the window is made visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reveal {
    /// Left as it is.
    Keep,
    /// Restored, shown and brought to the front, activated.
    Front,
    /// Shown (or restored) at its normal size and raised on top, not activated.
    FrontInactive,
    /// Shown minimized and not activated: a taskbar button, nothing on top of the
    /// user's work, nothing focused. A click on it opens the window with its dialog.
    MinimizedInactive,
}

/// How urgently the taskbar asks for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attention {
    /// Flashes a few times.
    Informational,
    /// Flashes until the window is brought to the front.
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShowPlan {
    pub reveal: Reveal,
    /// Give the window and its page the keyboard.
    pub focus: bool,
    pub attention: Option<Attention>,
}

/// The plan for showing the window; `None` once quitting has begun (the app is leaving,
/// nothing may bring its window back).
pub fn plan(by: ShowBy, seen: Seen, quitting: bool) -> Option<ShowPlan> {
    if quitting {
        return None;
    }
    Some(match by {
        ShowBy::User => ShowPlan {
            reveal: Reveal::Front,
            focus: true,
            attention: None,
        },
        ShowBy::App => ShowPlan {
            reveal: match seen {
                Seen::Hidden => Reveal::MinimizedInactive,
                Seen::Minimized | Seen::Open => Reveal::Keep,
            },
            focus: false,
            attention: Some(Attention::Informational),
        },
        ShowBy::Warning => ShowPlan {
            reveal: Reveal::FrontInactive,
            focus: false,
            attention: Some(Attention::Critical),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SEEN: [Seen; 3] = [Seen::Hidden, Seen::Minimized, Seen::Open];

    #[test]
    fn the_user_gets_the_window_in_front_with_the_keyboard() {
        for seen in ALL_SEEN {
            assert_eq!(
                plan(ShowBy::User, seen, false),
                Some(ShowPlan {
                    reveal: Reveal::Front,
                    focus: true,
                    attention: None
                }),
                "{seen:?}"
            );
        }
    }

    #[test]
    fn a_question_never_takes_the_keyboard_or_the_front() {
        assert_eq!(
            plan(ShowBy::App, Seen::Hidden, false),
            Some(ShowPlan {
                reveal: Reveal::MinimizedInactive,
                focus: false,
                attention: Some(Attention::Informational)
            })
        );
        // Minimized or open: left where it is, the taskbar asks.
        for seen in [Seen::Minimized, Seen::Open] {
            assert_eq!(
                plan(ShowBy::App, seen, false),
                Some(ShowPlan {
                    reveal: Reveal::Keep,
                    focus: false,
                    attention: Some(Attention::Informational)
                }),
                "{seen:?}"
            );
        }
    }

    #[test]
    fn a_warning_comes_up_on_top_but_leaves_the_keyboard_alone() {
        // Hidden, minimized or behind other windows: always at its normal size, on top.
        for seen in ALL_SEEN {
            assert_eq!(
                plan(ShowBy::Warning, seen, false),
                Some(ShowPlan {
                    reveal: Reveal::FrontInactive,
                    focus: false,
                    attention: Some(Attention::Critical)
                }),
                "{seen:?}"
            );
        }
    }

    #[test]
    fn nothing_shows_the_window_once_quitting_has_begun() {
        for by in [ShowBy::User, ShowBy::App, ShowBy::Warning] {
            for seen in ALL_SEEN {
                assert_eq!(plan(by, seen, true), None, "{by:?}, {seen:?}");
            }
        }
    }
}
