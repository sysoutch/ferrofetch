//! Asks before something that cannot be undone: says what it is about (with counts),
//! may offer one option (such as also deleting the files), and runs the action only on
//! the confirm button. While the option is ticked the text and the confirm button say
//! what the option adds ("…and delete files"), following the checkbox live. When the
//! dialog opens on something that deletes data, Cancel has the focus, so an Enter
//! pressed out of habit deletes nothing.

use std::sync::Arc;

use leptos::prelude::*;

use crate::components::modal::Modal;
use crate::i18n::{t, Key};

const TITLE_ID: &str = "confirm-title";
const OPTION_ID: &str = "confirm-option";

/// A checkbox that changes what the action does.
#[derive(Clone, Copy)]
pub struct ConfirmOption {
    pub label: Key,
    /// Whether it starts ticked.
    pub ticked: bool,
    /// The dialog's text while ticked (instead of the request's `text`).
    pub text_when_ticked: Key,
    /// The confirm button while ticked (instead of the request's `confirm`).
    pub confirm_when_ticked: Key,
}

#[derive(Clone)]
pub struct ConfirmRequest {
    pub title: Key,
    pub text: Key,
    /// What the confirm button says.
    pub confirm: Key,
    /// Labelled figures shown as they are (how many packages, how many links).
    pub counts: Vec<(Key, usize)>,
    pub option: Option<ConfirmOption>,
    /// The action deletes data even without the option (Cancel gets the focus).
    pub deletes: bool,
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
    let option = req.option;
    let ticked = RwSignal::new(option.is_some_and(|o| o.ticked));
    let cancel_first = req.deletes || ticked.get_untracked();
    let on_confirm = req.on_confirm.clone();
    let (title, text, confirm) = (req.title, req.text, req.confirm);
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
    // Text and button follow the checkbox.
    let text_now = move || match option {
        Some(o) if ticked.get() => t(o.text_when_ticked),
        _ => t(text),
    };
    let confirm_now = move || match option {
        Some(o) if ticked.get() => t(o.confirm_when_ticked),
        _ => t(confirm),
    };
    let checkbox = option.map(|o| {
        view! {
            <label class="check-field" for=OPTION_ID>
                <input
                    id=OPTION_ID
                    type="checkbox"
                    prop:checked=move || ticked.get()
                    on:change=move |event| ticked.set(event_target_checked(&event))
                />
                <span>{move || t(o.label)}</span>
            </label>
        }
    });
    view! {
        <h2 id=TITLE_ID class="modal-title">{move || t(title)}</h2>
        <p class="modal-text" aria-live="polite">{text_now}</p>
        <dl class="summary confirm-counts">{counts}</dl>
        {checkbox}
        <div class="modal-actions">
            <span class="modal-actions-gap"></span>
            <button
                type="button"
                class="button button-quiet"
                autofocus=cancel_first
                on:click=move |_| close.run(())
            >
                {move || t(Key::Cancel)}
            </button>
            <button
                type="button"
                class="button button-danger"
                autofocus=!cancel_first
                on:click=move |_| {
                    let with_option = ticked.get_untracked();
                    close.run(());
                    on_confirm(with_option);
                }
            >
                {confirm_now}
            </button>
        </div>
    }
}
