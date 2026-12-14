//! Settings the engine is given are brought into range, wherever they come from (a
//! hand-edited file, a save from the front end), and proxy passwords go to the secret
//! store only.

use std::path::Path;
use std::sync::Arc;

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::plugins::Registry;
use ferrofetch_core::storage::{proxy_key, MemorySecrets, SecretStore};
use ferrofetch_shared::{
    default_user_agent, ProxyEntry, ProxyKind, Settings, MAX_CHUNKS_BOUNDS, MAX_DOWNLOADS_BOUNDS,
    SPEED_LIMIT_BOUNDS, TIMEOUT_BOUNDS,
};
use tempfile::TempDir;

const SETTINGS_FILE: &str = "settings.json";

fn config(data: &Path, secrets: Arc<MemorySecrets>) -> EngineConfig {
    EngineConfig {
        data_dir: data.to_path_buf(),
        default_download_dir: data.join("dl"),
        secrets,
        retry_scale_ms: Some(10),
        registry: Arc::new(Registry::with_builtin()),
    }
}

/// Values no engine could run on: nothing at once, no connections, instant timeouts.
fn absurd(mut s: Settings) -> Settings {
    s.general.max_downloads = 0;
    s.general.max_chunks = 0;
    s.general.max_per_host = 1_000_000;
    s.general.speed_limit_bps = Some(1);
    s.connection.connect_timeout_secs = 0;
    s.connection.read_timeout_secs = u64::MAX;
    s.connection.user_agent = "broken\nheader".into();
    s.grabber.check_parallel = 0;
    s
}

fn assert_in_range(s: &Settings) {
    assert_eq!(s.general.max_downloads, MAX_DOWNLOADS_BOUNDS.min as u32);
    assert_eq!(s.general.max_chunks, MAX_CHUNKS_BOUNDS.min as u32);
    assert_eq!(s.general.speed_limit_bps, Some(SPEED_LIMIT_BOUNDS.min));
    assert_eq!(s.connection.connect_timeout_secs, TIMEOUT_BOUNDS.min);
    assert_eq!(s.connection.read_timeout_secs, TIMEOUT_BOUNDS.max);
    assert_eq!(s.connection.user_agent, default_user_agent());
    assert_eq!(s.grabber.check_parallel, 1);
}

#[tokio::test]
async fn a_hand_edited_file_is_brought_into_range_when_loaded() {
    let data = TempDir::new().unwrap();
    let mut on_disk = absurd(Settings::default());
    on_disk.general.download_dir = "relative".into();
    std::fs::write(
        data.path().join(SETTINGS_FILE),
        serde_json::to_string(&on_disk).unwrap(),
    )
    .unwrap();
    // A broken user agent would make the HTTP clients impossible to build: the engine
    // must still open.
    let engine = Engine::open(config(data.path(), Arc::default())).await.unwrap();
    let snap = engine.snapshot().await;
    assert_in_range(&snap.settings);
    assert_eq!(
        snap.settings.general.download_dir,
        data.path().join("dl").display().to_string(),
        "a folder that is not a full path is replaced by the default one"
    );
    engine.shutdown().await;
}

#[tokio::test]
async fn an_update_is_brought_into_range_and_keeps_the_folder() {
    let data = TempDir::new().unwrap();
    let engine = Engine::open(config(data.path(), Arc::default())).await.unwrap();
    let before = engine.snapshot().await.settings;
    let mut update = absurd(before.clone());
    update.general.download_dir = "not a full path".into();
    engine.update_settings(update).await.unwrap();
    let after = engine.snapshot().await.settings;
    assert_in_range(&after);
    assert_eq!(after.general.download_dir, before.general.download_dir);
    assert_eq!(after.revision, before.revision + 1);
    // And what was saved is what the engine runs on.
    engine.shutdown().await;
    let saved: Settings =
        serde_json::from_str(&std::fs::read_to_string(data.path().join(SETTINGS_FILE)).unwrap())
            .unwrap();
    assert_eq!(saved, after);
}

#[tokio::test]
async fn proxy_passwords_go_to_the_secret_store_only() {
    let data = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::open(config(data.path(), secrets.clone())).await.unwrap();
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies.push(ProxyEntry {
        enabled: true,
        kind: ProxyKind::Socks5,
        host: "proxy.example".into(),
        port: 1080,
        username: Some("alice".into()),
    });
    engine.update_settings(s).await.unwrap();
    let revision = engine.snapshot().await.settings.revision;

    // The host as typed (with blanks) names the same entry the clients look up.
    engine
        .set_proxy_password(" proxy.example ".into(), 1080, Some("pr0xy-secret".into()))
        .await;
    let key = proxy_key("proxy.example", 1080);
    assert_eq!(secrets.get(&key).as_deref(), Some("pr0xy-secret"));
    let snap = engine.snapshot().await;
    assert_eq!(snap.settings.revision, revision, "the settings did not change");
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    let file = std::fs::read_to_string(data.path().join(SETTINGS_FILE)).unwrap();
    assert!(!file.contains("pr0xy-secret"));

    engine.set_proxy_password("proxy.example".into(), 1080, None).await;
    assert_eq!(secrets.get(&key), None, "None deletes the entry");
    // Deleting what is not there is fine too.
    engine.set_proxy_password("other.example".into(), 3128, None).await;
    assert!(engine.snapshot().await.warnings.is_empty());
    engine.shutdown().await;
}
