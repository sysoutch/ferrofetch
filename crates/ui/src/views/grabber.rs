//! The Link Grabber tab. Its list view arrives in a later task; until then an empty
//! list says how to fill it and a full one says what it holds.

use ferrofetch_shared::ListKind;
use leptos::prelude::*;

use crate::components::empty_state::EmptyState;
use crate::components::icon::IconName;
use crate::components::list_summary::ListSummary;
use crate::i18n::Key;
use crate::state::stores;

#[component]
pub fn GrabberView() -> impl IntoView {
    let s = stores();
    let order = s.lists.order(ListKind::Grabber);
    let open_add = Callback::new(move |_| s.prefs.add_links_open.set(true));
    view! {
        <Show
            when=move || order.with(|o| !o.is_empty())
            fallback=move || {
                view! {
                    <EmptyState
                        icon=IconName::Grabber
                        title=Key::GrabberEmptyTitle
                        hint=Key::GrabberEmptyHint
                        action=(Key::AddLinks, open_add)
                    />
                }
            }
        >
            <ListSummary list=ListKind::Grabber icon=IconName::Grabber/>
        </Show>
    }
}
