//! "Scan deeper…" in the Link Grabber: how many levels of linked pages a deep scan of
//! the chosen web page links reads (1 to 3), and whether it also reads pages on other
//! sites. Scan sends `scan_deeper` for each page; Cancel and Escape close it unchanged.
//! The engine keeps the limits (pages and file links per scan, the checks' limits); the
//! dialog says the two budgets.

use ferrofetch_shared::links::{
    DEEP_SCAN_DEFAULT_DEPTH, DEEP_SCAN_MAX_DEPTH, DEEP_SCAN_MAX_FILES, DEEP_SCAN_MAX_PAGES,
};
use ferrofetch_shared::LinkId;
use leptos::html;
use leptos::prelude::*;

use crate::backend;
use crate::components::modal::Modal;
use crate::i18n::{t, Key};
use crate::state::perform;

const TITLE_ID: &str = "scan-deeper-title";
const DEPTH_ID: &str = "scan-deeper-depth";
const OTHER_SITES_ID: &str = "scan-deeper-other-sites";

/// The depths offered, with their words: 1 to `DEEP_SCAN_MAX_DEPTH`.
const DEPTHS: [(u8, Key); 3] = [
    (1, Key::ScanDepthOne),
    (2, Key::ScanDepthTwo),
    (3, Key::ScanDepthThree),
];
// Every depth the engine takes is offered, and no more.
const _: () = assert!(DEPTHS.len() == DEEP_SCAN_MAX_DEPTH as usize);

/// Shows the dialog for `request`'s page links while it is set; closing sets it to `None`.
#[component]
pub fn ScanDeeperDialog(
    request: RwSignal<Option<Vec<LinkId>>>,
    /// Runs when the dialog has closed, to put focus back on the list.
    on_closed: Callback<()>,
) -> impl IntoView {
    let close = Callback::new(move |_| {
        request.set(None);
        on_closed.run(());
    });
    view! {
        <Modal
            open=Signal::derive(move || request.with(Option::is_some))
            on_cancel=close
            labelled_by=TITLE_ID
            class="scan-deeper"
        >
            {move || request.get().map(|pages| view! { <Body pages=pages close=close/> })}
        </Modal>
    }
}

#[component]
fn Body(pages: Vec<LinkId>, close: Callback<()>) -> impl IntoView {
    let depth = RwSignal::new(DEEP_SCAN_DEFAULT_DEPTH);
    let other_sites = RwSignal::new(false);
    let select = NodeRef::<html::Select>::new();
    Effect::new(move |_| {
        if let Some(element) = select.get() {
            let _ = element.focus();
        }
    });
    let pages = StoredValue::new(pages);
    let submit = move || {
        let (depth, other_sites) = (depth.get_untracked(), other_sites.get_untracked());
        for id in pages.get_value() {
            perform(backend::scan_deeper(id, depth, other_sites));
        }
        close.run(());
    };
    view! {
        <form on:submit=move |event| {
            event.prevent_default();
            submit();
        }>
            <h2 id=TITLE_ID class="modal-title">{move || t(Key::ScanDeeperTitle)}</h2>
            <p class="modal-text">{move || t(Key::ScanDeeperText)}</p>
            <div class="form-grid">
                <label class="form-label" for=DEPTH_ID>{move || t(Key::ScanDeeperDepth)}</label>
                <div class="form-control">
                    <select
                        node_ref=select
                        id=DEPTH_ID
                        class="select form-wide"
                        on:change=move |event| {
                            if let Ok(chosen) = event_target_value(&event).parse::<u8>() {
                                depth.set(chosen);
                            }
                        }
                    >
                        {DEPTHS
                            .into_iter()
                            .map(|(level, label)| {
                                view! {
                                    <option value=level.to_string() prop:selected=move || depth.get() == level>
                                        {move || t(label)}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </div>
                <span class="form-label" aria-hidden="true"></span>
                <div class="form-control">
                    <label class="check-field" for=OTHER_SITES_ID>
                        <input
                            id=OTHER_SITES_ID
                            type="checkbox"
                            prop:checked=move || other_sites.get()
                            on:change=move |event| other_sites.set(event_target_checked(&event))
                        />
                        <span>{move || t(Key::ScanDeeperOtherSites)}</span>
                    </label>
                </div>
                <span class="form-label">{move || t(Key::ScanDeeperLimit)}</span>
                <div class="form-control">{DEEP_SCAN_MAX_PAGES}</div>
                <span class="form-label">{move || t(Key::ScanDeeperFileLimit)}</span>
                <div class="form-control">{DEEP_SCAN_MAX_FILES}</div>
            </div>
            <div class="modal-actions">
                <span class="modal-actions-gap"></span>
                <button type="button" class="button button-quiet" on:click=move |_| close.run(())>
                    {move || t(Key::Cancel)}
                </button>
                <button type="submit" class="button button-primary">
                    {move || t(Key::ScanDeeperSubmit)}
                </button>
            </div>
        </form>
    }
}
