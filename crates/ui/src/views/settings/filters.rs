//! Filters: rules that drop matching links from the Link Grabber. Any enabled rule
//! that matches drops the link; the test box names the first one.

use ferrofetch_shared::FilterRule;
use leptos::prelude::*;

use super::rules::rule_list;
use super::Page;
use crate::i18n::Key;
use crate::state::SettingsPage;

#[component]
pub fn FiltersPage() -> impl IntoView {
    view! {
        <Page page=SettingsPage::Filters note=Some(Key::FiltersOrderNote)>
            {rule_list::<FilterRule>()}
        </Page>
    }
}
