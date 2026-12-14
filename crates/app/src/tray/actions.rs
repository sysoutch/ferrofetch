//! What the tray menu's entries do. Start, Pause and Stop call the same engine methods
//! as the window's toolbar; the speed limit changes the settings the way a save from the
//! window does (based on the current revision, tried again when it was stale).

use ferrofetch_core::Engine;
use ferrofetch_shared::{RunState, Settings, SETTINGS_CHANGED_MEANWHILE};

/// How often a stale settings save is built again on newer settings before giving up
/// (each try reads the newest settings, so only a burst of changes can use them all).
const SAVE_ATTEMPTS: usize = 3;

/// The toolbar's pause button: pauses a running engine, resumes a paused one.
pub async fn toggle_pause(engine: &Engine, state: RunState) {
    engine.set_paused(state != RunState::Paused).await;
}

/// Switches the speed limit on or off, keeping its value.
pub async fn set_speed_limit(engine: &Engine, on: bool) -> Result<(), String> {
    update_settings(engine, |s| s.general.speed_limit_enabled = on).await
}

/// Applies `edit` to the engine's newest settings and saves them; a save refused as
/// stale is built again on the settings that are newer.
async fn update_settings(engine: &Engine, edit: impl Fn(&mut Settings)) -> Result<(), String> {
    let mut last_error = String::new();
    for _ in 0..SAVE_ATTEMPTS {
        let mut settings = engine.snapshot().await.settings;
        edit(&mut settings);
        match engine.update_settings(settings).await {
            Ok(()) => return Ok(()),
            Err(e) if e.to_string() == SETTINGS_CHANGED_MEANWHILE => last_error = e.to_string(),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_core::plugins::Registry;
    use ferrofetch_core::storage::MemorySecrets;
    use ferrofetch_core::EngineConfig;
    use std::sync::Arc;

    #[tokio::test]
    async fn the_speed_limit_switch_keeps_the_value_and_counts_a_revision() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(EngineConfig {
            data_dir: dir.path().to_path_buf(),
            default_download_dir: dir.path().to_path_buf(),
            secrets: Arc::new(MemorySecrets::default()),
            retry_scale_ms: None,
            registry: Arc::new(Registry::with_builtin()),
        })
        .await
        .unwrap();
        let mut settings = engine.snapshot().await.settings;
        settings.general.speed_limit_bps = Some(500 * 1024);
        engine.update_settings(settings).await.unwrap();
        let before = engine.snapshot().await.settings;

        set_speed_limit(&engine, true).await.unwrap();
        let after = engine.snapshot().await.settings;
        assert!(after.general.speed_limit_enabled);
        assert_eq!(after.general.speed_limit_bps, Some(500 * 1024));
        assert_eq!(after.revision, before.revision + 1);

        set_speed_limit(&engine, false).await.unwrap();
        assert!(!engine.snapshot().await.settings.general.speed_limit_enabled);
        engine.shutdown().await;
    }
}
