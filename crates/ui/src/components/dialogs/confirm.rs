//! Asks before something that cannot be undone: says what it is about (with counts),
//! may offer one option (such as also deleting the files, off unless the caller says
//! otherwise), and runs the action only on the confirm button. Cancel has the focus at
//! first, so Enter on a dialog that appeared unexpectedly does nothing harmful.

use std::sync::Arc;

use leptos::prelude::*;

use crate::components::modal::Modal;
use crate::i18n::{t, Key};

const TITLE_ID: &str = "confirm-title";
const OPTION_ID: &str = "confirm-option";

#[derive(Clone)]
pub struct ConfirmRequest {
    pub title: Key,
    pub text: Key,
    /// What the confirm button says.
    pub confirm: Key,
    /// Labelled figures shown as they are (how many packages, how many links).
    pub counts: Vec<(Key, usize)>,
    /// A checkbox and whether it starts ticked.
    pub option: Option<(Key, bool)>,
    /// Runs on confirm with the checkbox's state (`false` when there is none). A shared
    /// closure: the request is made in event handlers, outside any lasting view.
    pub on_confirm: Arc<dyn Fn(bool) + Send + Sync>,
}

#[component]
pub fn ConfirmDialog(request: RwSignal<Option<ConfirmRequest>>) -> impl IntoView {
    let close = Callback::new(move |_| request.set(None));
    view! {
        <Modal
            open=Signal::derive(move || request.with(Option::is_some))
            on_cancel=close
            labelled_by=TITLE_ID
            class="confirm"
        >
            {move || request.get().map(|req| view! { <ConfirmBody req=req close=close/> })}
        </Modal>
    }
}

#[component]
fn ConfirmBody(req: ConfirmRequest, close: Callback<()>) -> impl IntoView {
    let ticked = RwSignal::new(req.option.is_some_and(|(_, on)| on));
    let on_confirm = req.on_confirm.clone();
    let counts = req
        .counts
        .into_iter()
        .map(|(label, n)| {
            view! {
                <div class="summary-item">
                    <dt>{move || t(label)}</dt>
                    <dd>{n}</dd>
                </div>
            }
        })
        .collect_view();
    let option = req.option.map(|(label, _)| {
        view! {
            <label class="check-field" for=OPTION_ID>
                <input
                    id=OPTION_ID
                    type="checkbox"
                    prop:checked=move || ticked.get()
                    on:change=move |event| ticked.set(event_target_checked(&event))
                />
                <span>{move || t(label)}</span>
            </label>
        }
    });
    let (title, text, confirm) = (req.title, req.text, req.confirm);
    view! {
        <h2 id=TITLE_ID class="modal-title">{move || t(title)}</h2>
        <p class="modal-text">{move || t(text)}</p>
        <dl class="summary confirm-counts">{counts}</dl>
        {option}
        <div class="modal-actions">
            <span class="modal-actions-gap"></span>
            <button type="button" class="button button-quiet" autofocus on:click=move |_| close.run(())>
                {move || t(Key::Cancel)}
            </button>
            <button
                type="button"
                class="button button-danger"
                on:click=move |_| {
                    let with_option = ticked.get_untracked();
                    close.run(());
                    on_confirm(with_option);
                }
            >
                {move || t(confirm)}
            </button>
        </div>
    }
}
