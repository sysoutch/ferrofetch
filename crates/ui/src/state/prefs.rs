//! What the user chose in the window itself and the engine does not keep: open tab,
//! search text, whether the add-links dialog is open.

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

#[derive(Clone, Copy)]
pub struct Prefs {
    pub tab: RwSignal<Tab>,
    /// Filter text for the lists; the list views read it.
    pub search: RwSignal<String>,
    pub add_links_open: RwSignal<bool>,
}

impl Prefs {
    pub fn new() -> Self {
        Self {
            tab: RwSignal::new(Tab::Downloads),
            search: RwSignal::new(String::new()),
            add_links_open: RwSignal::new(false),
        }
    }
}
