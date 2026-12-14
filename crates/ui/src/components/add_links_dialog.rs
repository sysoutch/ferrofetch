//! A plain stand-in for the add-links dialog: paste text, send it to the Link Grabber.
//! A later task replaces it with the full dialog; the toolbar only sets
//! `prefs.add_links_open` (and `prefs.add_links_text` to start with a paste).

use ferrofetch_shared::{AddLinksRequest, Priority};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::backend;
use crate::components::modal::Modal;
use crate::i18n::{t, Key};
use crate::state::{notices, stores, Tab};

const TITLE_ID: &str = "add-links-title";
const TEXT_ID: &str = "add-links-text";

#[component]
pub fn AddLinksDialog() -> impl IntoView {
    let prefs = stores().prefs;
    let open = prefs.add_links_open;
    let text = prefs.add_links_text;
    let busy = RwSignal::new(false);
    let close = Callback::new(move |_| open.set(false));

    let submit = move || {
        let request = AddLinksRequest {
            text: text.get_untracked(),
            save_to: None,
            package_name: None,
            archive_password: None,
            priority: Priority::Default,
            auto_extract: None,
            auto_start: false,
        };
        busy.set(true);
        spawn_local(async move {
            let result = backend::add_links(request).await;
            busy.set(false);
            match result {
                Ok(()) => {
                    text.set(String::new());
                    open.set(false);
                    prefs.tab.set(Tab::Grabber);
                }
                Err(error) => notices::action_failed(error),
            }
        });
    };

    view! {
        <Modal open=open on_cancel=close labelled_by=TITLE_ID class="add-links">
            <form on:submit=move |event| {
                event.prevent_default();
                submit();
            }>
                <h2 id=TITLE_ID class="modal-title">{move || t(Key::AddLinksTitle)}</h2>
                <label class="field-label" for=TEXT_ID>{move || t(Key::AddLinksLabel)}</label>
                <textarea
                    id=TEXT_ID
                    class="text-input text-area"
                    spellcheck="false"
                    prop:value=move || text.get()
                    on:input=move |event| text.set(event_target_value(&event))
                ></textarea>
                <div class="modal-actions">
                    <span class="modal-actions-gap"></span>
                    <button type="button" class="button button-quiet" on:click=move |_| close.run(())>
                        {move || t(Key::Cancel)}
                    </button>
                    <button
                        type="submit"
                        class="button button-primary"
                        disabled=move || busy.get() || text.with(|t| t.trim().is_empty())
                    >
                        {move || t(Key::AddLinksSubmit)}
                    </button>
                </div>
            </form>
        </Modal>
    }
}
