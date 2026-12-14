//! "Set password…" in the Link Grabber: the archive password of the chosen packages,
//! in a password field with a show button. It starts with their password when they
//! share one; OK sends it to each package (`update_package`), an empty field removes
//! it. The text is gone when the dialog closes.

use ferrofetch_shared::{PackageId, PackagePatch};
use leptos::html;
use leptos::prelude::*;

use crate::backend;
use crate::components::modal::Modal;
use crate::components::password_input::PasswordInput;
use crate::i18n::{t, Key};
use crate::state::{perform, stores};

const TITLE_ID: &str = "set-password-title";
const INPUT_ID: &str = "set-password-input";

/// Shows the dialog for `request`'s packages while it is set; closing sets it to `None`.
#[component]
pub fn SetPasswordDialog(
    request: RwSignal<Option<Vec<PackageId>>>,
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
            class="set-password"
        >
            {move || request.get().map(|packages| view! { <Body packages=packages close=close/> })}
        </Modal>
    }
}

#[component]
fn Body(packages: Vec<PackageId>, close: Callback<()>) -> impl IntoView {
    // Their password when they all have the same one, read once.
    let shared = stores().lists.packages.with_untracked(|map| {
        let mut values = packages.iter().filter_map(|id| {
            map.get(id)
                .and_then(|p| p.try_with_untracked(|p| p.archive_password.clone()))
        });
        let first = values.next().flatten();
        values.all(|v| v == first).then_some(first).flatten()
    });
    let text = RwSignal::new(shared.unwrap_or_default());
    let input = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(element) = input.get() {
            let _ = element.focus();
            element.select();
        }
    });
    let packages = StoredValue::new(packages);
    let submit = move || {
        let typed = text.get_untracked();
        let value = (!typed.is_empty()).then_some(typed);
        for id in packages.get_value() {
            perform(backend::update_package(PackagePatch {
                id,
                name: None,
                save_to: None,
                comment: None,
                archive_password: Some(value.clone()),
                auto_extract: None,
            }));
        }
        close.run(());
    };
    view! {
        <form on:submit=move |event| {
            event.prevent_default();
            submit();
        }>
            <h2 id=TITLE_ID class="modal-title">{move || t(Key::SetPasswordTitle)}</h2>
            <p class="modal-text">{move || t(Key::SetPasswordText)}</p>
            <label class="field-label" for=INPUT_ID>{move || t(Key::PropPassword)}</label>
            <PasswordInput id=INPUT_ID value=text node=input/>
            <div class="modal-actions">
                <span class="modal-actions-gap"></span>
                <button type="button" class="button button-quiet" on:click=move |_| close.run(())>
                    {move || t(Key::Cancel)}
                </button>
                <button type="submit" class="button button-primary">
                    {move || t(Key::Ok)}
                </button>
            </div>
        </form>
    }
}
