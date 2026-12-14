//! The one window: created here (so web-view downloads can be refused), shown, hidden
//! and toggled from the tray, and kept in the tray on close when the settings say so.

use tauri::{
    AppHandle, Manager, Runtime, UserAttentionType, Webview, WebviewWindow, WebviewWindowBuilder,
    Window, WindowEvent,
};

mod plan;

pub use plan::ShowBy;

use crate::navigation;
use crate::state::AppState;
use plan::{plan, Reveal};

/// Label of the one window in `tauri.conf.json`.
pub const MAIN_WINDOW: &str = "main";

/// Builds the window from its entry in `tauri.conf.json` (which has `create: false`),
/// adding what the configuration cannot say: no download is ever started by the page.
pub fn create<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<WebviewWindow<R>> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_WINDOW)
        .cloned()
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    WebviewWindowBuilder::from_config(app, &config)?
        .on_download(|_webview, event| navigation::allow_download(&event))
        .build()
}

pub fn main<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
    app.get_webview_window(MAIN_WINDOW)
}

/// Shows the window as `by` calls for (`plan.rs`); nothing once quitting has begun.
pub fn show<R: Runtime>(app: &AppHandle<R>, by: ShowBy) {
    let Some(window) = main(app) else { return };
    let quitting = app.try_state::<AppState>().is_some_and(|s| s.closing());
    let hidden = !window.is_visible().unwrap_or(true);
    let Some(plan) = plan(by, hidden, quitting) else {
        return;
    };
    // Each step may fail on a window that is going away; none matters then.
    match plan.reveal {
        Reveal::Keep => {}
        Reveal::Front => {
            let _ = window.unminimize();
            let _ = page(&window).show();
            let _ = window.show();
        }
        Reveal::MinimizedInactive => {
            let _ = page(&window).show();
            show_minimized_inactive(&window);
        }
    }
    if plan.focus {
        let _ = window.set_focus();
        // After the web view was hidden, the keyboard would otherwise stay with the
        // window frame: give it to the page.
        let _ = page(&window).set_focus();
    }
    if plan.attention && !window.is_focused().unwrap_or(false) {
        let _ = window.request_user_attention(Some(UserAttentionType::Informational));
    }
}

/// A taskbar button without activating the window or putting it over anything. Tauri
/// 2.13 has no way to show a window without activating it (its `show` is
/// `ShowWindow(SW_SHOW)`; tao only shows inactive at creation), so this asks Windows
/// directly. tao's own "visible" flag stays off; that does no harm: its `hide` hides
/// regardless, and its `show` (on the user's request) restores and activates as usual.
#[cfg(windows)]
fn show_minimized_inactive<R: Runtime>(window: &WebviewWindow<R>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWMINNOACTIVE};
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: the handle is the live window's own; ShowWindow only changes its state.
        unsafe { ShowWindow(hwnd.0 as _, SW_SHOWMINNOACTIVE) };
    }
}

#[cfg(not(windows))]
fn show_minimized_inactive<R: Runtime>(window: &WebviewWindow<R>) {
    let _ = window.show();
    let _ = window.minimize();
}

/// Whether the window is in the tray (not shown at all). A minimized window counts as
/// shown: the user can see it in the taskbar.
pub fn is_hidden<R: Runtime>(app: &AppHandle<R>) -> bool {
    main(app).is_some_and(|window| !window.is_visible().unwrap_or(true))
}

/// Hides the window and tells the page so. WebView2 keeps a page "visible" while only
/// its window is hidden (checked: `document.hidden` stayed `false`), so the page would
/// go on drawing its speed graph in the tray; hiding the web view itself makes
/// `document.hidden` true and fires `visibilitychange`, which the graph already obeys.
pub fn hide<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = main(app) {
        let _ = window.hide();
        let _ = page(&window).hide();
    }
}

/// The web view inside the window.
fn page<R: Runtime>(window: &WebviewWindow<R>) -> &Webview<R> {
    window.as_ref()
}

/// The tray icon's click: hides a window that can be seen, shows one that cannot.
pub fn toggle<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = main(app) else { return };
    let seen = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    if seen {
        hide(app);
    } else {
        show(app, ShowBy::User);
    }
}

/// `Builder::on_window_event`: with `tray.close_to_tray` on, closing the main window only
/// hides it, and the app (and its downloads) go on in the tray. Off, the close goes on to
/// the usual bounded shutdown (`exit.rs`).
pub fn on_event<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    if window.label() != MAIN_WINDOW {
        return;
    }
    let app = window.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.settings().tray.close_to_tray {
        api.prevent_close();
        hide(app);
    }
}
