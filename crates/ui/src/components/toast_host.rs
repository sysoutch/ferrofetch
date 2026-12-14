//! Engine notices and failed actions as short-lived toasts. A few are on screen at a
//! time; the rest wait their turn. Warnings stay until dismissed.

use std::time::Duration;

use leptos::prelude::*;

use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state::notices::{Toast, ToastAction, ToastKind};
use crate::state::stores;

/// More than this crowds the list area; the rest are queued.
const MAX_VISIBLE_TOASTS: usize = 3;
/// Long enough to read a package name and a reason.
const TOAST_LIFETIME: Duration = Duration::from_secs(6);

#[component]
pub fn ToastHost() -> impl IntoView {
    let toasts = stores().notices.toasts;
    let visible = move || {
        toasts.with(|t| {
            t.iter()
                .take(MAX_VISIBLE_TOASTS)
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let queued = move || toasts.with(|t| t.len().saturating_sub(MAX_VISIBLE_TOASTS));
    view! {
        <section class="toasts" aria-label=move || t(Key::NotificationsLabel)>
            <ol class="toast-list" aria-live="polite">
                <For each=visible key=|toast| toast.id let:toast>
                    <ToastItem toast=toast/>
                </For>
            </ol>
            <Show when=move || { queued() > 0 }>
                <p class="toast-queue">
                    <span>{move || t(Key::MoreNotifications)}</span>
                    <span class="count-badge">{queued}</span>
                </p>
            </Show>
        </section>
    }
}

#[component]
fn ToastItem(toast: Toast) -> impl IntoView {
    let notices = stores().notices;
    let id = toast.id;
    // The clock starts when the toast is shown, not when it was queued.
    if !toast.sticky {
        if let Ok(handle) = set_timeout_with_handle(move || notices.dismiss(id), TOAST_LIFETIME) {
            on_cleanup(move || handle.clear());
        }
    }
    let (icon, kind) = match toast.kind {
        ToastKind::Success => (IconName::Success, "success"),
        ToastKind::Error => (IconName::Error, "error"),
        ToastKind::Warning => (IconName::Warning, "warning"),
    };
    let title = toast.title;
    let action = toast.action.map(|action| {
        let label = match action {
            ToastAction::AskFileExistsAgain => Key::AskEachTime,
        };
        view! {
            <button
                type="button"
                class="button toast-action"
                on:click=move |_| {
                    run_action(action);
                    notices.dismiss(id);
                }
            >
                {move || t(label)}
            </button>
        }
    });
    view! {
        <li class="toast" data-kind=kind>
            <span class="toast-icon">
                <Icon name=icon/>
            </span>
            <div class="toast-body">
                <p class="toast-title">{move || t(title)}</p>
                {toast
                    .details
                    .into_iter()
                    .map(|line| view! { <p class="toast-detail">{line}</p> })
                    .collect_view()}
                {action}
            </div>
            <button
                type="button"
                class="icon-button"
                aria-label=move || t(Key::Dismiss)
                title=move || t(Key::Dismiss)
                on:click=move |_| notices.dismiss(id)
            >
                <Icon name=IconName::Close/>
            </button>
        </li>
    }
}

fn run_action(action: ToastAction) {
    match action {
        ToastAction::AskFileExistsAgain => {
            stores().prompts.memory.update(|m| m.forget_file_exists())
        }
    }
}
