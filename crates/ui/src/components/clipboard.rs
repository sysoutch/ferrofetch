//! Putting text on the clipboard (Copy URL). The shell writes it, so its clipboard
//! watcher knows the text is the app's own and does not add the links again. Reading is
//! never done here (a paste brings its own text).

use leptos::task::spawn_local;

use crate::backend;
use crate::i18n::Key;
use crate::state::notices::{self, ToastKind};
use crate::state::stores;

/// Copies `text` and says so; a refusal becomes a failure notice.
pub fn copy_text(text: String) {
    spawn_local(async move {
        match backend::copy_text(text).await {
            Ok(()) => stores()
                .notices
                .push(ToastKind::Success, Key::UrlCopied, Vec::new(), false),
            Err(error) => notices::action_failed(error),
        }
    });
}
