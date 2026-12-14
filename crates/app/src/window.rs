//! The one window: created here (so web-view downloads can be refused), shown, hidden
//! and toggled from the tray, and kept in the tray on close when the settings say so.

use tauri::{
    AppHandle, Manager, Runtime, Webview, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent,
};

use crate::navigation;
use crate::state::AppState;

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

pub fn show<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = main(app) {
        // Each step may fail on a window that is going away; none matters then.
        let _ = window.unminimize();
        let _ = page(&window).show();
        let _ = window.show();
        let _ = window.set_focus();
        // After the web view was hidden, the keyboard would otherwise stay with the
        // window frame: give it to the page.
        let _ = page(&window).set_focus();
    }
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
        show(app);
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
