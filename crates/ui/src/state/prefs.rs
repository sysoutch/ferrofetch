//! What the user chose in the window itself and the engine does not keep: open tab,
//! search text, whether the add-links dialog is open and the text it starts with, and
//! the settings page last shown (for the session).

use leptos::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Downloads,
    Grabber,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Downloads, Tab::Grabber, Tab::Settings];
}

/// The pages of the Settings tab, in the order the page list shows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    #[default]
    General,
    Connections,
    Grabber,
    Packagizer,
    Filters,
    Extraction,
    Video,
    Logins,
    Appearance,
    Tray,
    All,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 12] = [
        SettingsPage::General,
        SettingsPage::Connections,
        SettingsPage::Grabber,
        SettingsPage::Packagizer,
        SettingsPage::Filters,
        SettingsPage::Extraction,
        SettingsPage::Video,
        SettingsPage::Logins,
        SettingsPage::Appearance,
        SettingsPage::Tray,
        SettingsPage::All,
        SettingsPage::About,
    ];
}

#[derive(Clone, Copy)]
pub struct Prefs {
    pub tab: RwSignal<Tab>,
    /// Filter text for the lists; the list views read it.
    pub search: RwSignal<String>,
    pub add_links_open: RwSignal<bool>,
    /// What the add-links dialog holds; a paste into a list puts its text here.
    pub add_links_text: RwSignal<String>,
    /// The settings page shown; kept while the app runs, so coming back to the Settings
    /// tab shows the page left.
    pub settings_page: RwSignal<SettingsPage>,
}

impl Prefs {
    pub fn new() -> Self {
        Self {
            tab: RwSignal::new(Tab::Downloads),
            search: RwSignal::new(String::new()),
            add_links_open: RwSignal::new(false),
            add_links_text: RwSignal::new(String::new()),
            settings_page: RwSignal::new(SettingsPage::default()),
        }
    }
}
