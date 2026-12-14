//! The when-finished countdown: every download is done and the computer is about to
//! sleep or shut down. Shows the time left as the shell counts it, and one button,
//! Cancel, which has the focus; Escape cancels too. Cancelling closes the dialog at once
//! and tells the shell (`cancel_on_finish`); the shell's closing message follows.

use ferrofetch_shared::view::format;
use ferrofetch_shared::{Countdown, OnFinish};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::components::modal::Modal;
use crate::i18n::{language, t, Key};
use crate::state::{notices, stores};

const TITLE_ID: &str = "countdown-title";

#[component]
pub fn CountdownDialog() -> impl IntoView {
    let countdown = stores().countdown;
    let cancel = Callback::new(move |_| {
        countdown.set(None);
        spawn_local(async {
            if let Err(error) = backend::cancel_on_finish().await {
                notices::action_failed(error);
            }
        });
    });
    view! {
        <Modal
            open=Signal::derive(move || countdown.with(Option::is_some))
            on_cancel=cancel
            labelled_by=TITLE_ID
            class="countdown"
        >
            {move || {
                // One body per countdown: the ticks only change its text.
                countdown.with(|c| c.map(|c| c.action)).map(|action| {
                    view! { <CountdownBody action=action cancel=cancel/> }
                })
            }}
        </Modal>
    }
}

#[component]
fn CountdownBody(action: OnFinish, cancel: Callback<()>) -> impl IntoView {
    let countdown = stores().countdown;
    let title = match action {
        OnFinish::Sleep => Key::CountdownSleepTitle,
        _ => Key::CountdownShutdownTitle,
    };
    let left = move || {
        countdown.with(|c: &Option<Countdown>| {
            let seconds = c.map(|c| c.seconds_left).unwrap_or_default();
            format::eta(Some(u64::from(seconds)), language())
        })
    };
    view! {
        <h2 id=TITLE_ID class="modal-title">{move || t(title)}</h2>
        <p class="modal-text">{move || t(Key::CountdownText)}</p>
        // A timer: readable at any moment, but not announced every second.
        <p class="countdown-left" role="timer">
            <span class="countdown-time">{left}</span>
            " "
            <span class="countdown-caption">{move || t(Key::CountdownLeft)}</span>
        </p>
        <div class="modal-actions">
            <span class="modal-actions-gap"></span>
            <button
                type="button"
                class="button button-primary"
                autofocus=true
                on:click=move |_| cancel.run(())
            >
                {move || t(Key::Cancel)}
            </button>
        </div>
    }
}
