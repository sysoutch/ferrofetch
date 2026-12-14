//! Questions the engine asks the user (file exists, archive password) and the answers.

use ferrofetch_shared::PromptAnswer;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn answer_prompt(
    state: State<'_, AppState>,
    id: u64,
    answer: PromptAnswer,
) -> Result<(), String> {
    state.engine().await?.answer_prompt(id, answer).await;
    Ok(())
}
