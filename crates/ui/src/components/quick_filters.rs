//! The Link Grabber's side panel of quick filters: hosts, file types and availability,
//! each entry with how many links of the whole list have it and a checkbox. Unticking
//! hides those links (and a package left with none); the filters combine with the
//! search, and like it they decide what per-link actions act on. What is unticked is
//! kept for the session only (`Lists::filter_off`). The rules are
//! `ferrofetch_shared::view::filters`, tested there.

use ferrofetch_shared::view::filters::{
    build_quick_filters, passes, FileType, QuickFilters, AVAILABILITY_ORDER,
};
use ferrofetch_shared::view::sort::availability_rank;
use ferrofetch_shared::{LinkInfo, ListKind};
use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::components::tree_table::availability_look;
use crate::i18n::{t, Key};
use crate::state::stores;

const TITLE_ID: &str = "qf-title";

fn type_label(kind: FileType) -> Key {
    match kind {
        FileType::Archive => Key::TypeArchive,
        FileType::Video => Key::TypeVideo,
        FileType::Audio => Key::TypeAudio,
        FileType::Image => Key::TypeImage,
        FileType::Document => Key::TypeDocument,
        FileType::Executable => Key::TypeExecutable,
        FileType::DiskImage => Key::TypeDiskImage,
        FileType::Other => Key::TypeOther,
    }
}

/// The panel's groups and how many links the filters hide now.
#[derive(Clone, Debug, Default, PartialEq)]
struct PanelState {
    groups: QuickFilters,
    hidden: usize,
}

#[component]
pub fn QuickFilterPanel() -> impl IntoView {
    let lists = stores().lists;
    let off = lists.filter_off;
    // Over the whole Link Grabber list. It reads the Grabber's links themselves (a
    // check result changes the counts); progress only ever reaches Downloads links.
    let state = Memo::new(move |_| {
        let order = lists.order(ListKind::Grabber).get();
        let off = off.get();
        let links: Vec<LinkInfo> = lists.links.with(|links| {
            lists.packages.with(|packages| {
                order
                    .iter()
                    .filter_map(|id| packages.get(id))
                    .filter_map(|p| p.try_with(|p| p.links.clone()))
                    .flatten()
                    .filter_map(|id| links.get(&id).and_then(|l| l.try_get()))
                    .collect()
            })
        });
        let refs: Vec<&LinkInfo> = links.iter().collect();
        PanelState {
            groups: build_quick_filters(&refs, &off),
            hidden: links.iter().filter(|l| !passes(l, &off)).count(),
        }
    });

    let hosts = move || {
        state.with(|s| {
            s.groups
                .hosts
                .iter()
                .map(|h| h.0.clone())
                .collect::<Vec<_>>()
        })
    };
    let types = move || state.with(|s| s.groups.types.iter().map(|e| e.0).collect::<Vec<_>>());
    let availability = move || {
        state.with(|s| {
            s.groups
                .availability
                .iter()
                .map(|e| availability_rank(e.0))
                .collect::<Vec<_>>()
        })
    };

    view! {
        <aside class="qf" aria-labelledby=TITLE_ID>
            <div class="qf-head">
                <h2 id=TITLE_ID class="qf-title">
                    <Icon name=IconName::Funnel/>
                    <span>{move || t(Key::QuickFiltersLabel)}</span>
                </h2>
                <Show when=move || off.with(|o| !o.is_empty())>
                    <button
                        type="button"
                        class="button qf-reset"
                        on:click=move |_| off.set(Default::default())
                    >
                        {move || t(Key::FilterShowAll)}
                        <span class="count-badge" aria-hidden="true">{move || state.with(|s| s.hidden)}</span>
                    </button>
                </Show>
            </div>
            <Show when=move || state.with(|s| !s.groups.hosts.is_empty())>
                <fieldset class="qf-group">
                    <legend class="qf-legend">{move || t(Key::FilterHosts)}</legend>
                    <ul class="qf-list">
                        <For each=hosts key=|h| h.clone() let:host>
                            <HostEntry host=host state=state/>
                        </For>
                    </ul>
                </fieldset>
            </Show>
            <Show when=move || state.with(|s| !s.groups.types.is_empty())>
                <fieldset class="qf-group">
                    <legend class="qf-legend">{move || t(Key::FilterTypes)}</legend>
                    <ul class="qf-list">
                        <For each=types key=|k| *k let:kind>
                            <TypeEntry kind=kind state=state/>
                        </For>
                    </ul>
                </fieldset>
            </Show>
            <Show when=move || state.with(|s| !s.groups.availability.is_empty())>
                <fieldset class="qf-group">
                    <legend class="qf-legend">{move || t(Key::FilterAvailability)}</legend>
                    <ul class="qf-list">
                        <For each=availability key=|r| *r let:rank>
                            <AvailabilityEntry rank=rank state=state/>
                        </For>
                    </ul>
                </fieldset>
            </Show>
        </aside>
    }
}

/// One checkbox with its name and count. The name and count are read from the
/// panel's state, so a check result updates the count in place, focus and all.
#[component]
fn Entry(
    #[prop(into)] name: Signal<String>,
    count: Signal<usize>,
    shown: Signal<bool>,
    on_change: Callback<bool>,
    #[prop(optional)] icon: Option<IconName>,
) -> impl IntoView {
    view! {
        <li>
            <label class="qf-entry" class:is-off=move || !shown.get()>
                <input
                    type="checkbox"
                    prop:checked=move || shown.get()
                    on:change=move |event| on_change.run(event_target_checked(&event))
                />
                {icon.map(|icon| view! { <Icon name=icon/> })}
                <span class="qf-name" title=move || name.get()>{move || name.get()}</span>
                <span class="qf-count">{move || count.get()}</span>
            </label>
        </li>
    }
}

#[component]
fn HostEntry(host: String, state: Memo<PanelState>) -> impl IntoView {
    let off = stores().lists.filter_off;
    let key = host.clone();
    let entry = Memo::new(move |_| {
        state.with(|s| {
            s.groups
                .hosts
                .iter()
                .find(|h| h.0 == key)
                .map(|h| (h.1, h.2))
                .unwrap_or((0, true))
        })
    });
    let toggled = host.clone();
    view! {
        <Entry
            name=host
            count=Signal::derive(move || entry.get().0)
            shown=Signal::derive(move || entry.get().1)
            on_change=Callback::new(move |on: bool| off.update(|o| o.set_host(&toggled, on)))
        />
    }
}

#[component]
fn TypeEntry(kind: FileType, state: Memo<PanelState>) -> impl IntoView {
    let off = stores().lists.filter_off;
    let entry = Memo::new(move |_| {
        state.with(|s| {
            s.groups
                .types
                .iter()
                .find(|e| e.0 == kind)
                .map(|e| (e.1, e.2))
                .unwrap_or((0, true))
        })
    });
    view! {
        <Entry
            name=Signal::derive(move || t(type_label(kind)).to_string())
            count=Signal::derive(move || entry.get().0)
            shown=Signal::derive(move || entry.get().1)
            on_change=Callback::new(move |on: bool| off.update(|o| o.set_type(kind, on)))
        />
    }
}

#[component]
fn AvailabilityEntry(rank: u8, state: Memo<PanelState>) -> impl IntoView {
    let off = stores().lists.filter_off;
    let availability = AVAILABILITY_ORDER
        .into_iter()
        .find(|a| availability_rank(*a) == rank)
        .unwrap_or_default();
    let entry = Memo::new(move |_| {
        state.with(|s| {
            s.groups
                .availability
                .iter()
                .find(|e| e.0 == availability)
                .map(|e| (e.1, e.2))
                .unwrap_or((0, true))
        })
    });
    let (label, icon, _) = availability_look(availability);
    view! {
        <Entry
            name=Signal::derive(move || t(label).to_string())
            count=Signal::derive(move || entry.get().0)
            shown=Signal::derive(move || entry.get().1)
            on_change=Callback::new(move |on: bool| off.update(|o| o.set_availability(availability, on)))
            icon=icon
        />
    }
}
