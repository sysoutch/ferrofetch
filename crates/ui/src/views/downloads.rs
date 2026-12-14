//! The Downloads tab. Its list view arrives in a later task; until then an empty list
//! says how to fill it and a full one says what it holds.

use ferrofetch_shared::ListKind;
use leptos::prelude::*;

use crate::components::empty_state::EmptyState;
use crate::components::icon::IconName;
use crate::components::list_summary::ListSummary;
use crate::i18n::Key;
use crate::state::stores;

#[component]
pub fn DownloadsView() -> impl IntoView {
    let s = stores();
    let order = s.lists.order(ListKind::Downloads);
    let open_add = Callback::new(move |_| s.prefs.add_links_open.set(true));
    view! {
        <Show
            when=move || order.with(|o| !o.is_empty())
            fallback=move || {
                view! {
                    <EmptyState
                        icon=IconName::Downloads
                        title=Key::DownloadsEmptyTitle
                        hint=Key::DownloadsEmptyHint
                        action=(Key::AddLinks, open_add)
                    />
                }
            }
        >
            <ListSummary list=ListKind::Downloads icon=IconName::Downloads/>
        </Show>
    }
}
