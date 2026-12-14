//! A modal built on `<dialog>`: the browser keeps focus inside it, makes the rest of
//! the page inert, closes it on Escape (reported as a cancel) and returns focus to
//! where it was when it closes.

use leptos::html;
use leptos::prelude::*;

#[component]
pub fn Modal(
    #[prop(into)] open: Signal<bool>,
    /// Escape was pressed; the owner decides what that means.
    on_cancel: Callback<()>,
    /// Id of the element that names the dialog.
    labelled_by: &'static str,
    #[prop(optional)] class: &'static str,
    children: Children,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    Effect::new(move |_| {
        let want_open = open.get();
        if let Some(element) = dialog.get() {
            if want_open && !element.open() {
                let _ = element.show_modal();
            } else if !want_open && element.open() {
                element.close();
            }
        }
    });
    view! {
        <dialog
            node_ref=dialog
            class=format!("modal {class}")
            aria-labelledby=labelled_by
            on:cancel=move |event: web_sys::Event| {
                // The owner closes it by changing `open`, so the two never disagree.
                event.prevent_default();
                on_cancel.run(());
            }
        >
            {children()}
        </dialog>
    }
}
