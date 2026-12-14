//! Desktop notifications for finished and failed packages, as the tray settings ask.
//! `notification_for` decides (tested); `show` hands the result to the notification
//! plugin.

use ferrofetch_shared::{Language, Notice, TraySettings};
use tauri::plugin::PermissionState;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::state::AppState;

/// Shows the notification `notice` calls for under the current settings, if any.
pub fn on_notice(app: &AppHandle, notice: &Notice) {
    let settings = app.state::<AppState>().settings();
    if let Some(toast) = notification_for(notice, &settings.tray, settings.appearance.language) {
        show(app, toast);
    }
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
}
