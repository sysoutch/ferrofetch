//! Desktop notifications for finished and failed packages, as the tray settings ask.
//! `notification_for` decides (tested); `show` hands the result to the notification
//! plugin.

use ferrofetch_shared::{EngineEvent, Language, Notice, TraySettings, EVENT_ENGINE};
use tauri::plugin::PermissionState;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::power::PowerAction;
use crate::state::AppState;

/// Shows the notification `notice` calls for under the current settings, if any.
pub fn on_notice(app: &AppHandle, notice: &Notice) {
    let settings = app.state::<AppState>().settings();
    if let Some(toast) = notification_for(notice, &settings.tray, settings.appearance.language) {
        show(app, toast);
    }
}

/// The warning that the computer is about to sleep or shut down. Sent whatever the
/// finished/failed settings say: it is a safety warning, not a report.
pub fn warn_countdown(app: &AppHandle, action: PowerAction, seconds: u32) {
    let language = app.state::<AppState>().settings().appearance.language;
    show(app, countdown_warning(action, seconds, language));
}

/// The when-finished Sleep or Shutdown cannot be run on this machine: said in the window
/// (as a warning, like the engine's own) and as a notification, since the window may be
/// in the tray. The app keeps running.
pub fn warn_action_refused(app: &AppHandle, action: PowerAction, reason: &str) {
    let language = app.state::<AppState>().settings().appearance.language;
    let toast = action_refused(action, reason, language);
    let text = format!("{}. {}", toast.title, toast.body);
    if let Err(e) = app.emit(EVENT_ENGINE, EngineEvent::Notice(Notice::Warning { text })) {
        eprintln!("A warning could not be sent to the window: {e}");
    }
    show(app, toast);
}

/// Hands `toast` to the system. The plugin's permission flow as its documentation asks:
/// check, and ask once if not granted yet (on Windows both answer "granted"; whether a
/// toast appears is then up to the user's Windows settings, which are left alone).
fn show(app: &AppHandle, toast: Toast) {
    let notifications = app.notification();
    let mut permission = notifications
        .permission_state()
        .unwrap_or(PermissionState::Denied);
    if permission != PermissionState::Granted {
        permission = notifications
            .request_permission()
            .unwrap_or(PermissionState::Denied);
    }
    if permission != PermissionState::Granted {
        return;
    }
    if let Err(e) = notifications
        .builder()
        .title(toast.title)
        .body(toast.body)
        .show()
    {
        eprintln!("A notification could not be shown: {e}");
    }
}

/// One notification: a title and the package name (and why it failed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub title: &'static str,
    pub body: String,
}

/// The countdown warning's text: what happens, in how many seconds, and how to stop it.
pub fn countdown_warning(action: PowerAction, seconds: u32, language: Language) -> Toast {
    let body = match (language, action) {
        (Language::En, PowerAction::Sleep) => {
            format!("The computer goes to sleep in {seconds} seconds. Open Ferrofetch to cancel.")
        }
        (Language::En, PowerAction::Shutdown) => {
            format!("The computer shuts down in {seconds} seconds. Open Ferrofetch to cancel.")
        }
        (Language::De, PowerAction::Sleep) => format!(
            "Der Computer wechselt in {seconds} Sekunden in den Ruhezustand. Öffnen Sie Ferrofetch, um abzubrechen."
        ),
        (Language::De, PowerAction::Shutdown) => format!(
            "Der Computer wird in {seconds} Sekunden heruntergefahren. Öffnen Sie Ferrofetch, um abzubrechen."
        ),
    };
    Toast {
        title: all_finished_title(language),
        body,
    }
}

/// What is said when the when-finished action is refused: what did not happen, and the
/// reason as the shell found it.
pub fn action_refused(action: PowerAction, reason: &str, language: Language) -> Toast {
    let body = match (language, action) {
        (Language::En, PowerAction::Sleep) => format!("The computer was not put to sleep. {reason}"),
        (Language::En, PowerAction::Shutdown) => format!("The computer was not shut down. {reason}"),
        (Language::De, PowerAction::Sleep) => {
            format!("Der Computer wurde nicht in den Ruhezustand versetzt. {reason}")
        }
        (Language::De, PowerAction::Shutdown) => {
            format!("Der Computer wurde nicht heruntergefahren. {reason}")
        }
    };
    Toast {
        title: all_finished_title(language),
        body,
    }
}

/// The notification for `notice`, or `None` when it is not one the user asked for.
pub fn notification_for(notice: &Notice, tray: &TraySettings, language: Language) -> Option<Toast> {
    match notice {
        Notice::PackageFinished { name } if tray.notify_finished => Some(Toast {
            title: finished_title(language),
            body: name.clone(),
        }),
        Notice::PackageFailed { name, reason } if tray.notify_failed => Some(Toast {
            title: failed_title(language),
            body: format!("{name}\n{reason}"),
        }),
        _ => None,
    }
}

/// The window's notice texts, word for word.
fn finished_title(language: Language) -> &'static str {
    match language {
        Language::En => "Package finished",
        Language::De => "Paket fertig",
    }
}

fn all_finished_title(language: Language) -> &'static str {
    match language {
        Language::En => "All downloads are finished",
        Language::De => "Alle Downloads sind fertig",
    }
}

fn failed_title(language: Language) -> &'static str {
    match language {
        Language::En => "Package failed",
        Language::De => "Paket fehlgeschlagen",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished() -> Notice {
        Notice::PackageFinished {
            name: "Holiday photos".into(),
        }
    }

    fn failed() -> Notice {
        Notice::PackageFailed {
            name: "Big iso".into(),
            reason: "The server refused the file.".into(),
        }
    }

    #[test]
    fn one_notification_per_package_with_its_name() {
        let tray = TraySettings::default();
        assert_eq!(
            notification_for(&finished(), &tray, Language::En),
            Some(Toast {
                title: "Package finished",
                body: "Holiday photos".into()
            })
        );
        assert_eq!(
            notification_for(&failed(), &tray, Language::De),
            Some(Toast {
                title: "Paket fehlgeschlagen",
                body: "Big iso\nThe server refused the file.".into()
            })
        );
        // Other notices are the window's business.
        assert_eq!(
            notification_for(&Notice::AllFinished, &tray, Language::En),
            None
        );
        let warning = Notice::Warning { text: "w".into() };
        assert_eq!(notification_for(&warning, &tray, Language::En), None);
    }

    #[test]
    fn none_while_its_setting_is_off() {
        let mut tray = TraySettings {
            notify_finished: false,
            ..TraySettings::default()
        };
        assert_eq!(notification_for(&finished(), &tray, Language::En), None);
        assert!(notification_for(&failed(), &tray, Language::En).is_some());
        tray = TraySettings {
            notify_failed: false,
            ..TraySettings::default()
        };
        assert_eq!(notification_for(&failed(), &tray, Language::En), None);
        assert!(notification_for(&finished(), &tray, Language::En).is_some());
    }

    #[test]
    fn a_refused_action_says_what_did_not_happen_and_why() {
        let why = "The program for this was not found (/usr/bin/systemctl).";
        assert_eq!(
            action_refused(PowerAction::Sleep, why, Language::En),
            Toast {
                title: "All downloads are finished",
                body: format!("The computer was not put to sleep. {why}")
            }
        );
        assert_eq!(
            action_refused(PowerAction::Shutdown, why, Language::En).body,
            format!("The computer was not shut down. {why}")
        );
        assert_eq!(
            action_refused(PowerAction::Sleep, why, Language::De),
            Toast {
                title: "Alle Downloads sind fertig",
                body: format!("Der Computer wurde nicht in den Ruhezustand versetzt. {why}")
            }
        );
        assert_eq!(
            action_refused(PowerAction::Shutdown, why, Language::De).body,
            format!("Der Computer wurde nicht heruntergefahren. {why}")
        );
    }

    #[test]
    fn the_countdown_warning_names_the_action_and_the_seconds() {
        assert_eq!(
            countdown_warning(PowerAction::Sleep, 60, Language::En),
            Toast {
                title: "All downloads are finished",
                body: "The computer goes to sleep in 60 seconds. Open Ferrofetch to cancel.".into()
            }
        );
        assert_eq!(
            countdown_warning(PowerAction::Shutdown, 60, Language::En).body,
            "The computer shuts down in 60 seconds. Open Ferrofetch to cancel."
        );
        assert_eq!(
            countdown_warning(PowerAction::Sleep, 45, Language::De),
            Toast {
                title: "Alle Downloads sind fertig",
                body: "Der Computer wechselt in 45 Sekunden in den Ruhezustand. Öffnen Sie Ferrofetch, um abzubrechen.".into()
            }
        );
        assert_eq!(
            countdown_warning(PowerAction::Shutdown, 60, Language::De).body,
            "Der Computer wird in 60 Sekunden heruntergefahren. Öffnen Sie Ferrofetch, um abzubrechen."
        );
    }
}
