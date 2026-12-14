//! Stand-in for a list that has content, until the list view takes this place: how
//! many packages and links it holds.

use ferrofetch_shared::ListKind;
use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state::stores;

#[component]
pub fn ListSummary(list: ListKind, icon: IconName) -> impl IntoView {
    let lists = stores().lists;
    let packages = Memo::new(move |_| lists.order(list).with(Vec::len));
    let links = Memo::new(move |_| lists.link_count(list));
    view! {
        <div class="empty-state">
            <span class="empty-icon">
                <Icon name=icon/>
            </span>
            <dl class="summary">
                <div class="summary-item">
                    <dt>{move || t(Key::SummaryPackages)}</dt>
                    <dd>{move || packages.get()}</dd>
                </div>
                <div class="summary-item">
                    <dt>{move || t(Key::SummaryLinks)}</dt>
                    <dd>{move || links.get()}</dd>
                </div>
            </dl>
            <p class="empty-hint">{move || t(Key::SummaryHint)}</p>
        </div>
    }
}
