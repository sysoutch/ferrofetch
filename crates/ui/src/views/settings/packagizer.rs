//! Packagizer: rules that set a link's folder, package, priority and flags. Rules are
//! applied from the top; for each field the first matching rule that sets it wins.

use ferrofetch_shared::PackagizerRule;
use leptos::prelude::*;

use super::rules::rule_list;
use super::Page;
use crate::i18n::Key;
use crate::state::SettingsPage;

#[component]
pub fn PackagizerPage() -> impl IntoView {
    view! {
        <Page page=SettingsPage::Packagizer note=Some(Key::PackagizerOrderNote)>
            {rule_list::<PackagizerRule>()}
        </Page>
    }
}
