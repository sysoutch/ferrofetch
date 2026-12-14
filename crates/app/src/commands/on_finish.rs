//! The window's answer to the when-finished countdown.

use tauri::AppHandle;

use crate::on_finish::control;

/// Cancels a when-finished Sleep or Shutdown that is counting down (the dialog's Cancel
/// and Escape). Without one, it only closes a dialog that may still be showing.
#[tauri::command]
pub fn cancel_on_finish(app: AppHandle) {
    control::cancel(&app);
}
