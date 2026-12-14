//! The tray icon: a left click shows or hides the window; its menu starts, pauses and
//! stops the downloads, switches the speed limit and quits; its tooltip shows the total
//! speed. Texts follow `appearance.language`, and the menu follows the engine's run
//! state and settings, whoever changed them.

pub mod actions;
pub mod menu;
pub mod speed;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ferrofetch_shared::view::run_controls::{pause_enabled, pause_pressed, stop_enabled};
use ferrofetch_shared::{EngineEvent, LinkInfo, RunState};
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};
use tokio::time::MissedTickBehavior;

use crate::exit;
use crate::state::AppState;
use crate::window;
use menu::Entry;
use speed::{tooltip, SpeedTally, APP_NAME};

/// Id of the one tray icon.
const TRAY_ID: &str = "main";
/// The tooltip changes at most this often, however fast progress arrives.
const TOOLTIP_EVERY: Duration = Duration::from_secs(1);

/// The tray's parts and what it shows, managed by Tauri.
pub struct Tray {
    icon: TrayIcon,
    show_hide: MenuItem<Wry>,
    start: MenuItem<Wry>,
    pause: CheckMenuItem<Wry>,
    stop: MenuItem<Wry>,
    speed_limit: CheckMenuItem<Wry>,
    quit: MenuItem<Wry>,
    shown: Mutex<Shown>,
}

/// What the tray reflects of the engine.
#[derive(Default)]
struct Shown {
    run_state: RunState,
    speeds: SpeedTally,
    tooltip: String,
}

impl Tray {
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Builds the icon and its menu; called once from `setup`.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let language = app.state::<AppState>().settings().appearance.language;
    let item = |entry: Entry| {
        MenuItem::with_id(app, entry.id(), entry.label(language), true, None::<&str>)
    };
    let check = |entry: Entry| {
        CheckMenuItem::with_id(
            app,
            entry.id(),
            entry.label(language),
            true,
            false,
            None::<&str>,
        )
    };
    let (show_hide, start, stop, quit) = (
        item(Entry::ShowHide)?,
        item(Entry::Start)?,
        item(Entry::Stop)?,
        item(Entry::Quit)?,
    );
    let (pause, speed_limit) = (check(Entry::Pause)?, check(Entry::SpeedLimit)?);
    let menu = Menu::with_items(
        app,
        &[
            &show_hide,
            &PredefinedMenuItem::separator(app)?,
            &start,
            &pause,
            &stop,
            &PredefinedMenuItem::separator(app)?,
            &speed_limit,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(APP_NAME)
        .menu(&menu)
        // The left button shows and hides the window; the menu is on the right one.
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu)
        .on_tray_icon_event(on_icon);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let icon = builder.build(app)?;
    app.manage(Tray {
        icon,
        show_hide,
        start,
        pause,
        stop,
        speed_limit,
        quit,
        shown: Mutex::new(Shown {
            tooltip: APP_NAME.into(),
            ..Shown::default()
        }),
    });
    refresh(app);
    start_tooltip_clock(app);
    Ok(())
}

/// Takes the icon out of the notification area for good (the app is leaving). Done
/// explicitly: the managed `Tray` holds a handle to the icon until the process is gone,
/// and Windows would otherwise keep a dead icon until the mouse passes over it.
pub fn remove(app: &AppHandle) {
    if let Some(tray) = app.try_state::<Tray>() {
        let _ = tray.icon.set_visible(false);
    }
    let _ = app.remove_tray_by_id(TRAY_ID);
}

/// The engine as it was when the shell began to follow it.
pub fn started(app: &AppHandle, run_state: RunState, links: &[LinkInfo]) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    {
        let mut shown = tray.shown();
        shown.run_state = run_state;
        shown.speeds.reset_from(links);
    }
    refresh(app);
}

/// Every engine event passes here (after the settings copy is up to date).
pub fn on_event(app: &AppHandle, event: &EngineEvent) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    tray.shown().speeds.apply(event);
    // Progress only moves the tooltip, which has its own clock; these change the menu.
    let menu_changes = matches!(
        event,
        EngineEvent::RunStateChanged(_)
            | EngineEvent::SettingsChanged(_)
            | EngineEvent::LinksUpserted(_)
            | EngineEvent::Removed { .. }
    );
    if let EngineEvent::RunStateChanged(state) = event {
        tray.shown().run_state = *state;
    }
    if menu_changes {
        refresh(app);
    }
}

/// Puts texts, ticks and what can be clicked in line with the language, the run state
/// and the settings. Each call is cheap: a few menu updates.
fn refresh(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    let settings = app.state::<AppState>().settings();
    let language = settings.appearance.language;
    let (run_state, transfers) = {
        let shown = tray.shown();
        (shown.run_state, shown.speeds.transfers())
    };
    let labelled: [(&MenuItem<Wry>, Entry); 4] = [
        (&tray.show_hide, Entry::ShowHide),
        (&tray.start, Entry::Start),
        (&tray.stop, Entry::Stop),
        (&tray.quit, Entry::Quit),
    ];
    for (item, entry) in labelled {
        let _ = item.set_text(entry.label(language));
    }
    let _ = tray.pause.set_text(Entry::Pause.label(language));
    let _ = tray.speed_limit.set_text(Entry::SpeedLimit.label(language));
    let _ = tray.pause.set_enabled(pause_enabled(run_state));
    let _ = tray.pause.set_checked(pause_pressed(run_state));
    let _ = tray.stop.set_enabled(stop_enabled(run_state, transfers));
    // Without a limit set there is nothing to switch on.
    let _ = tray
        .speed_limit
        .set_enabled(settings.general.speed_limit_bps.is_some());
    let _ = tray
        .speed_limit
        .set_checked(settings.general.speed_limit_enabled);
}

/// Updates the tooltip once a second at most, and only when its text changed.
fn start_tooltip_clock(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut clock = tokio::time::interval(TOOLTIP_EVERY);
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            clock.tick().await;
            let Some(tray) = app.try_state::<Tray>() else {
                return;
            };
            let language = app.state::<AppState>().settings().appearance.language;
            let text = {
                let mut shown = tray.shown();
                let text = tooltip(shown.speeds.total_bps(), language);
                if text == shown.tooltip {
                    continue;
                }
                shown.tooltip = text.clone();
                text
            };
            let _ = tray.icon.set_tooltip(Some(text));
        }
    });
}

fn on_icon(icon: &TrayIcon, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        window::toggle(icon.app_handle());
    }
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    let Some(entry) = Entry::from_id(event.id().as_ref()) else {
        return;
    };
    match entry {
        Entry::ShowHide => window::toggle(app),
        Entry::Quit => exit::quit(app),
        Entry::Start | Entry::Pause | Entry::Stop | Entry::SpeedLimit => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { run_engine_entry(&app, entry).await });
        }
    }
}

async fn run_engine_entry(app: &AppHandle, entry: Entry) {
    let Ok(engine) = app.state::<AppState>().engine().await else {
        return;
    };
    let run_state = app
        .try_state::<Tray>()
        .map(|t| t.shown().run_state)
        .unwrap_or_default();
    match entry {
        Entry::Start => engine.start().await,
        Entry::Pause => actions::toggle_pause(&engine, run_state).await,
        Entry::Stop => engine.stop().await,
        Entry::SpeedLimit => {
            let on = !app
                .state::<AppState>()
                .settings()
                .general
                .speed_limit_enabled;
            if let Err(e) = actions::set_speed_limit(&engine, on).await {
                eprintln!("The speed limit could not be switched from the tray: {e}");
            }
        }
        Entry::ShowHide | Entry::Quit => {}
    }
    // A check mark the menu flipped by itself goes back to what is true if the engine
    // changed nothing (a refused save, a pause that did not apply).
    refresh(app);
}
