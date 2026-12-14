//! Reordering a settings list: Move up and Move down buttons for the keyboard, a drag
//! handle for the pointer. A drag shows a line where the row would land and moves it on
//! release (`ferrofetch_shared::view::list_edit::drop_target`); Escape or leaving the
//! window cancels it. Pointer events, not HTML drag and drop: the desktop shell takes
//! the window's drag and drop for files dropped onto it.

use ferrofetch_shared::view::list_edit::drop_target;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use super::editable;
use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};

/// The attribute every draggable row carries (`data-row`), holding its index; the
/// row the dragged one would land next to carries `data-drop` (`marker`).
const ROW_ATTRIBUTE: &str = "data-row";
/// Half a row: above it the drop goes before the row, below it after.
const HALF: f64 = 2.0;

/// One list's drag in progress, shared by its rows.
#[derive(Clone, Copy)]
pub struct DragState {
    /// The row being dragged.
    from: RwSignal<Option<usize>>,
    /// The row the pointer is over, and whether in its lower half.
    over: RwSignal<Option<(usize, bool)>>,
    /// `(from, to)`: move the item at `from` so it ends at `to`.
    on_move: Callback<(usize, usize)>,
    /// The id of the element that holds the rows, so a drag only finds its own rows.
    list_id: &'static str,
}

impl DragState {
    pub fn new(list_id: &'static str, on_move: Callback<(usize, usize)>) -> Self {
        Self {
            from: RwSignal::new(None),
            over: RwSignal::new(None),
            on_move,
            list_id,
        }
    }

    /// `before` or `after` for the row the dragged one would land next to; tracked.
    pub fn marker(&self, index: usize) -> Option<&'static str> {
        let from = self.from.get()?;
        let (over, after) = self.over.get()?;
        if over != index || drop_target(from, over, after) == from {
            return None;
        }
        Some(if after { "after" } else { "before" })
    }

    /// Whether this row is the one being dragged; tracked.
    pub fn is_moving(&self, index: usize) -> bool {
        self.from.get() == Some(index)
    }

    fn cancel(&self) {
        self.from.set(None);
        self.over.set(None);
    }

    /// The row under the pointer, if it belongs to this list.
    fn row_at(&self, x: f64, y: f64) -> Option<(usize, bool)> {
        let document = web_sys::window()?.document()?;
        let element = document.element_from_point(x as f32, y as f32)?;
        let row = element
            .closest(&format!("#{} [{ROW_ATTRIBUTE}]", self.list_id))
            .ok()??;
        let index = row.get_attribute(ROW_ATTRIBUTE)?.parse().ok()?;
        let rect = row.get_bounding_client_rect();
        Some((index, y > rect.top() + rect.height() / HALF))
    }
}

/// The grip a row is dragged by. Hidden from assistive technology: the move buttons do
/// the same from the keyboard.
#[component]
pub fn DragHandle(
    /// The row's place now; it changes when rows move above it.
    #[prop(into)]
    index: Signal<usize>,
    drag: DragState,
) -> impl IntoView {
    let editable = editable();
    let finish = move || {
        if let (Some(from), Some((over, after))) =
            (drag.from.get_untracked(), drag.over.get_untracked())
        {
            let to = drop_target(from, over, after);
            if to != from {
                drag.on_move.run((from, to));
            }
        }
        drag.cancel();
    };
    view! {
        <span
            class="drag-handle"
            class:is-off=move || !editable.get()
            aria-hidden="true"
            title=move || t(Key::DragToReorder)
            on:pointerdown=move |event: web_sys::PointerEvent| {
                if event.button() != 0 || !editable.get_untracked() {
                    return;
                }
                event.prevent_default();
                // A field still being typed in commits before its row moves: leaving it
                // does that, as a click on a move button would.
                let focused = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.active_element())
                    .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
                if let Some(field) = focused {
                    let _ = field.blur();
                }
                if let Some(target) = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                    let _ = target.set_pointer_capture(event.pointer_id());
                }
                drag.from.set(Some(index.get_untracked()));
                drag.over.set(None);
            }
            on:pointermove=move |event: web_sys::PointerEvent| {
                if drag.from.get_untracked().is_none() {
                    return;
                }
                let over = drag.row_at(f64::from(event.client_x()), f64::from(event.client_y()));
                if drag.over.get_untracked() != over {
                    drag.over.set(over);
                }
            }
            on:pointerup=move |_| finish()
            on:pointercancel=move |_| drag.cancel()
            on:keydown=move |event: web_sys::KeyboardEvent| {
                if event.key() == "Escape" {
                    drag.cancel();
                }
            }
        >
            <Icon name=IconName::Grip/>
        </span>
    }
}

/// Move up and Move down for the row at `index` of a list of `len` rows.
#[component]
pub fn MoveButtons(
    /// The row's place now.
    #[prop(into)]
    index: Signal<usize>,
    #[prop(into)] len: Signal<usize>,
    on_move: Callback<(usize, usize)>,
) -> impl IntoView {
    let editable = editable();
    view! {
        <button
            type="button"
            class="icon-button"
            aria-label=move || t(Key::MenuMoveUp)
            title=move || t(Key::MenuMoveUp)
            disabled=move || !editable.get() || index.get() == 0
            on:click=move |_| {
                let at = index.get_untracked();
                if at > 0 {
                    on_move.run((at, at - 1));
                }
            }
        >
            <Icon name=IconName::ArrowUp/>
        </button>
        <button
            type="button"
            class="icon-button"
            aria-label=move || t(Key::MenuMoveDown)
            title=move || t(Key::MenuMoveDown)
            disabled=move || { !editable.get() || index.get() + 1 >= len.get() }
            on:click=move |_| {
                let at = index.get_untracked();
                on_move.run((at, at + 1));
            }
        >
            <Icon name=IconName::ArrowDown/>
        </button>
    }
}
