//! The one window: created here (so web-view downloads can be refused), shown, hidden
//! and toggled from the tray, and kept in the tray on close when the settings say so.

use tauri::{
    AppHandle, Manager, Runtime, UserAttentionType, Webview, WebviewWindow, WebviewWindowBuilder,
    Window, WindowEvent,
};

mod focus_debt;
mod plan;

pub use plan::ShowBy;

use crate::navigation;
use crate::state::AppState;
use focus_debt::FocusDebt;
use plan::{plan, Attention, Reveal, Seen};

/// The page is owed the keyboard after an inactive show (see `focus_debt.rs`).
static PAGE_FOCUS_DEBT: FocusDebt = FocusDebt::new();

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
    let seen = if !window.is_visible().unwrap_or(true) {
        Seen::Hidden
    } else if window.is_minimized().unwrap_or(false) {
        Seen::Minimized
    } else {
        Seen::Open
    };
    let Some(plan) = plan(by, seen, quitting) else {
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
        Reveal::FrontInactive => {
            let _ = page(&window).show();
            inactive::show_on_top(&window);
        }
        Reveal::MinimizedInactive => {
            let _ = page(&window).show();
            inactive::show_minimized(&window);
        }
    }
    if !plan.focus {
        PAGE_FOCUS_DEBT.owe();
    }
    if plan.focus {
        let _ = window.set_focus();
        // After the web view was hidden, the keyboard would otherwise stay with the
        // window frame: give it to the page.
        let _ = page(&window).set_focus();
    }
    if let Some(attention) = plan.attention {
        if !window.is_focused().unwrap_or(false) {
            let kind = match attention {
                Attention::Informational => UserAttentionType::Informational,
                Attention::Critical => UserAttentionType::Critical,
            };
            let _ = window.request_user_attention(Some(kind));
        }
    }
}

/// Showing the window without activating it. Tauri 2.13 has no way to do that (its
/// `show` is `ShowWindow(SW_SHOW)`; tao shows a window inactive only at creation), so
/// on Windows this asks Windows directly. tao's own "visible" flag stays off. Its `show`
/// (on the user's request) then still restores and activates, and its `is_visible` asks
/// Windows; but its `hide` does nothing while the flag is already off (seen in the real
/// app: the window stayed on screen), so `window::hide` also hides through `hide_window`.
#[cfg(windows)]
mod inactive {
    use tauri::{Runtime, WebviewWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindowAsync, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
    };

    // These run on whichever thread handles the engine's events (an async runtime
    // thread), not on the window's own thread. Both calls are the asynchronous kind:
    // Windows posts the change to the window's thread instead of waiting on it, so no
    // thread can block another.

    /// Hides the window whatever tao believes about it (see above).
    pub fn hide_window<R: Runtime>(window: &WebviewWindow<R>) {
        if let Ok(hwnd) = window.hwnd() {
            // SAFETY: the handle is the live window's own; the call only posts a state
            // change to that window's thread.
            unsafe { ShowWindowAsync(hwnd.0 as _, SW_HIDE) };
        }
    }

    /// A taskbar button only: not activated, nothing put over the user's work.
    pub fn show_minimized<R: Runtime>(window: &WebviewWindow<R>) {
        if let Ok(hwnd) = window.hwnd() {
            // SAFETY: the handle is the live window's own; the call only posts a state
            // change to that window's thread.
            unsafe { ShowWindowAsync(hwnd.0 as _, SW_SHOWMINNOACTIVE) };
        }
    }

    /// At its normal size (restored if minimized) and on top of the other windows, but
    /// not activated: the keyboard stays where the user is typing.
    pub fn show_on_top<R: Runtime>(window: &WebviewWindow<R>) {
        if let Ok(hwnd) = window.hwnd() {
            let hwnd = hwnd.0 as _;
            // SAFETY: as above; both calls only post changes to the window's thread.
            unsafe {
                ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    0,
                    0,
                    0,
                    0,
                    SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
            }
        }
    }
}

/// Elsewhere (the app is Windows-first; Linux and macOS builds only have to work): the
/// toolkits have no inactive show, so these show the window normally, which on macOS
/// and GTK brings it to the front and gives it the keyboard. The minimized form then
/// minimizes it again at once.
#[cfg(not(windows))]
mod inactive {
    use tauri::{Runtime, WebviewWindow};

    /// tao's own hide is enough here: nothing showed the window behind its back.
    pub fn hide_window<R: Runtime>(_window: &WebviewWindow<R>) {}

    pub fn show_minimized<R: Runtime>(window: &WebviewWindow<R>) {
        let _ = window.show();
        let _ = window.minimize();
    }

    pub fn show_on_top<R: Runtime>(window: &WebviewWindow<R>) {
        let _ = window.unminimize();
        let _ = window.show();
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
        inactive::hide_window(&window);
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
    if window.label() != MAIN_WINDOW {
        return;
    }
    // The window became the active one after the app showed it without the keyboard (a
    // taskbar click after a question or the countdown): the page gets the keyboard once,
    // so Esc and Enter reach its dialog.
    if let WindowEvent::Focused(focused) = event {
        if PAGE_FOCUS_DEBT.on_focused(*focused) {
            if let Some(webview) = main(window.app_handle()) {
                let _ = page(&webview).set_focus();
            }
        }
        return;
    }
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let app = window.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.settings().tray.close_to_tray {
        api.prevent_close();
        hide(app);
    }
}
